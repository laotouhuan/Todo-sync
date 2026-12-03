use serde::{Deserialize, Serialize};
use std::{fs, io::ErrorKind, path::PathBuf, sync::Mutex};
use tauri::{AppHandle, Manager, State};
use tauri_plugin_global_shortcut::{GlobalShortcutExt, Shortcut, ShortcutState};

#[derive(Clone, Deserialize, Serialize)]
pub struct Preferences {
    toggle: String,
    quick_add: String,
}

impl Default for Preferences {
    fn default() -> Self {
        Self {
            toggle: "Alt+T".into(),
            quick_add: "Alt+Q".into(),
        }
    }
}

type Bindings = [Option<Shortcut>; 2];

impl Preferences {
    fn bindings(&self) -> Result<Bindings, String> {
        fn parse(value: &str, label: &str) -> Result<Option<Shortcut>, String> {
            if value.trim().is_empty() {
                return Ok(None);
            }
            let key = value
                .trim()
                .parse::<Shortcut>()
                .map_err(|_| format!("{label}的组合无效，请输入类似 Alt+T 的组合"))?;
            if key.mods.is_empty() {
                return Err(format!("{label}需要至少一个修饰键，如 Alt 或 Ctrl"));
            }
            Ok(Some(key))
        }
        let keys = [
            parse(&self.toggle, "显示／隐藏主窗口")?,
            parse(&self.quick_add, "快速添加")?,
        ];
        if keys[0].is_some() && keys[0] == keys[1] {
            return Err("两个操作需要使用不同的快捷键".into());
        }
        Ok(keys)
    }
}

#[derive(Clone, Default, Serialize)]
pub struct SettingsView {
    preferences: Preferences,
    warning: String,
}

#[derive(Default)]
pub struct Runtime {
    settings: Mutex<SettingsView>,
    // 注册表与事件路由分开加锁，调用系统注册接口期间仍可分派已有快捷键。
    registered: Mutex<Vec<Shortcut>>,
    active: Mutex<Bindings>,
}

fn path(app: &AppHandle) -> Result<PathBuf, String> {
    Ok(crate::todo_store::get_config_path(app)?.with_file_name("shortcuts.json"))
}

fn load(app: &AppHandle) -> Result<Preferences, String> {
    match fs::read_to_string(path(app)?) {
        Ok(json) => serde_json::from_str(&json).map_err(|e| e.to_string()),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(Preferences::default()),
        Err(e) => Err(e.to_string()),
    }
}

fn test_instance() -> bool {
    cfg!(debug_assertions) && std::env::var_os("TODO_UI_TEST").is_some()
}

fn register(app: &AppHandle, key: Shortcut) -> Result<(), String> {
    app.global_shortcut()
        .register(key)
        .map_err(|_| format!("无法注册 {key}，组合可能已被占用，请更换"))
}

pub fn initialize(app: &AppHandle) {
    let runtime = Runtime::default();
    let mut view = SettingsView::default();
    let mut keys = [None, None];
    match load(app) {
        Ok(prefs) => {
            let parsed = prefs.bindings();
            view.preferences = prefs;
            match parsed {
                Ok(bindings) if !test_instance() => {
                    for (slot, key) in bindings.into_iter().enumerate() {
                        if let Some(key) = key {
                            match register(app, key) {
                                Ok(()) => {
                                    keys[slot] = Some(key);
                                    runtime.registered.lock().unwrap().push(key);
                                }
                                Err(e) => view.warning.push_str(&format!("{e}。")),
                            }
                        }
                    }
                }
                Err(e) => view.warning = e,
                _ => {}
            }
        }
        Err(e) => view.warning = format!("读取快捷键设置失败：{e}"),
    }
    if !view.warning.is_empty() {
        log::warn!("{}", view.warning);
    }
    *runtime.active.lock().unwrap() = keys;
    *runtime.settings.lock().unwrap() = view;
    app.manage(runtime);
}

pub fn plugin() -> tauri::plugin::TauriPlugin<tauri::Wry> {
    tauri_plugin_global_shortcut::Builder::new()
        .with_handler(|app, shortcut, event| {
            if event.state != ShortcutState::Pressed {
                return;
            }
            let Some(runtime) = app.try_state::<Runtime>() else {
                return;
            };
            let keys = *runtime.active.lock().unwrap();
            if keys[0].as_ref() == Some(shortcut) {
                crate::toggle_window(app);
            } else if keys[1].as_ref() == Some(shortcut) {
                crate::quick_add(app);
            }
        })
        .build()
}

#[tauri::command]
pub fn get_shortcuts(runtime: State<'_, Runtime>) -> SettingsView {
    runtime.settings.lock().unwrap().clone()
}

// 先取得新增组合，再保存。注册冲突或写盘失败时，只释放本次新增的组合。
fn apply(
    registered: &mut Vec<Shortcut>,
    desired: Bindings,
    mut register: impl FnMut(Shortcut) -> Result<(), String>,
    mut unregister: impl FnMut(Shortcut) -> Result<(), String>,
    commit: impl FnOnce() -> Result<(), String>,
) -> Result<String, String> {
    let old = registered.clone();
    let result = desired
        .into_iter()
        .flatten()
        .try_for_each(|key| {
            if !registered.contains(&key) {
                register(key)?;
                registered.push(key);
            }
            Ok(())
        })
        .and_then(|()| commit());
    let mut warnings = vec![];
    registered.retain(|key| {
        let keep = if result.is_ok() {
            desired.contains(&Some(*key))
        } else {
            old.contains(key)
        };
        if keep {
            return true;
        }
        match unregister(*key) {
            Ok(()) => false,
            Err(e) => {
                warnings.push(format!("释放 {key} 失败：{e}"));
                true
            }
        }
    });
    let warning = warnings.join("。");
    result.map(|()| warning.clone()).map_err(|e| {
        if warning.is_empty() {
            e
        } else {
            format!("{e}。{warning}")
        }
    })
}

#[tauri::command]
pub fn save_shortcuts(
    app: AppHandle,
    runtime: State<'_, Runtime>,
    preferences: Preferences,
) -> Result<SettingsView, String> {
    let keys = preferences.bindings()?;
    let path = path(&app)?;
    let json = serde_json::to_string_pretty(&preferences).map_err(|e| e.to_string())?;
    let mut registered = runtime.registered.lock().unwrap();
    let desired = if test_instance() { [None, None] } else { keys };
    let warning = apply(
        &mut registered,
        desired,
        |key| register(&app, key),
        |key| {
            app.global_shortcut()
                .unregister(key)
                .map_err(|e| e.to_string())
        },
        || {
            crate::todo_store::atomic_write(&path, &json)?;
            *runtime.active.lock().unwrap() = desired;
            Ok(())
        },
    )?;
    let view = SettingsView {
        preferences,
        warning,
    };
    *runtime.settings.lock().unwrap() = view.clone();
    Ok(view)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_duplicates_and_disabled_actions() {
        let mut prefs = Preferences::default();
        assert_eq!(
            prefs.bindings().unwrap(),
            [
                Some("alt+t".parse().unwrap()),
                Some("alt+q".parse().unwrap())
            ]
        );
        prefs.quick_add = " ALT + t ".into();
        assert!(prefs.bindings().is_err());
        prefs.quick_add.clear();
        assert_eq!(prefs.bindings().unwrap()[1], None);
        prefs.toggle = "Q".into();
        assert!(prefs.bindings().is_err());
    }

    #[test]
    fn swap_reuses_keys_and_failure_preserves_existing_registration() {
        let [Some(t), Some(q)] = Preferences::default().bindings().unwrap() else {
            panic!()
        };
        let mut registered = vec![t, q];
        apply(
            &mut registered,
            [Some(q), Some(t)],
            |_| panic!(),
            |_| panic!(),
            || Ok(()),
        )
        .unwrap();
        let other = "Alt+Z".parse().unwrap();
        let busy = "Alt+X".parse().unwrap();
        for conflict in [false, true] {
            let result = apply(
                &mut registered,
                [Some(other), Some(busy)],
                |key| {
                    if conflict && key == busy {
                        Err("占用".into())
                    } else {
                        Ok(())
                    }
                },
                |key| {
                    assert!(key == other || key == busy);
                    Ok(())
                },
                || {
                    assert!(!conflict);
                    Err("写入失败".into())
                },
            );
            assert!(result.is_err());
            assert_eq!(registered, vec![t, q]);
        }
        apply(
            &mut registered,
            [None, Some(t)],
            |_| panic!(),
            |key| {
                assert_eq!(key, q);
                Ok(())
            },
            || Ok(()),
        )
        .unwrap();
        assert_eq!(registered, vec![t]);
    }
}
