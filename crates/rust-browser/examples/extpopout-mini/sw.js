// Opens, moves and closes a window with the calls Bitwarden uses.
const log = (m) => fetch("http://127.0.0.1:47615/log", { method: "POST", body: m });
const call = (f, ...a) => new Promise((r) => f(...a, (v) => r(JSON.stringify(v ?? null).slice(0, 700) + (chrome.runtime.lastError ? " ERROR " + chrome.runtime.lastError.message : ""))));
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const url = chrome.runtime.getURL("popup/index.html") + "?uilocation=popout&singleActionPopout=auth_unlockExtension";
chrome.tabs.onRemoved.addListener((id) => log("tabs.onRemoved " + id));
chrome.runtime.onMessage.addListener((m, sender) => { run(sender.tab); });
async function run(tab) {
  await sleep(1500);
  await log("sender window: " + await call(chrome.windows.get, tab.windowId, {}));
  await log("create: " + await call(chrome.windows.create, { url, type: "popup", focused: true, width: 380, height: 630, left: 600, top: 90 }));
  await sleep(5000);
  const tabs = await chrome.tabs.query({ url: chrome.runtime.getURL("popup/index.html") + "*" });
  await log("tabs: " + JSON.stringify(tabs.map((t) => [t.id, t.windowId, t.url])));
  if (!tabs.length) return;
  await log("update: " + await call(chrome.windows.update, tabs[0].windowId, { focused: true, width: 380, height: 630, left: 600, top: 90 }));
  await sleep(5000);
  await log("remove: " + await call(chrome.windows.remove, tabs[0].windowId));
}
