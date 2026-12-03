import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';
import { browserHarness, waitFor } from './browserHarness.mjs';

const mock = await readFile(new URL('../src/tauri-mock.js', import.meta.url), 'utf8');
const browser = await browserHarness(mock);
try {
    await waitFor(browser, "document.readyState === 'complete'");
    await browser.evaluate("document.getElementById('settings-btn').click()");
    await waitFor(browser, "document.getElementById('settings-modal').classList.contains('active')");
    await browser.evaluate(`document.querySelector('[data-target="panel-pref"]').click()`);
    const open = async () => {
        await browser.evaluate("document.getElementById('edit-shortcuts').click()");
        await waitFor(browser, "document.getElementById('shortcut-dialog').open");
    };
    const form = "document.getElementById('shortcut-form')";
    const values = () => browser.evaluate(`Object.fromEntries(new FormData(${form}))`);
    await open();
    assert.deepEqual(await values(), { toggle: 'Alt+T', quick_add: 'Alt+Q' });
    await browser.evaluate(`${form}.elements.quick_add.value = 'Alt+T'; ${form}.requestSubmit()`);
    await waitFor(browser, "document.getElementById('shortcut-status').textContent.includes('不同')");
    await browser.evaluate(`${form}.elements.toggle.value = ''; ${form}.requestSubmit()`);
    await waitFor(browser, "!document.getElementById('shortcut-dialog').open");
    await open();
    assert.deepEqual(await values(), { toggle: '', quick_add: 'Alt+T' });
    await browser.evaluate(`${form}.elements.quick_add.value = 'Alt+X'; document.getElementById('shortcut-cancel').click()`);
    await open();
    assert.equal((await values()).quick_add, 'Alt+T');
    console.log('快捷键默认值、重复提示、关闭、保存和取消均通过');
} finally {
    await browser.close();
}
