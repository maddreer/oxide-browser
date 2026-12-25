// Toolbar click: tell every frame in the tab. A frame that has a video opens its panel and answers.
chrome.action.onClicked.addListener(async (tab) => {
  let found = false;
  try { found = await chrome.tabs.sendMessage(tab.id, { type: 'wideglide-toggle' }); } catch (e) { /* no content script here */ }
  chrome.action.setBadgeText({ tabId: tab.id, text: found ? '' : '?' });
  chrome.action.setTitle({ tabId: tab.id, title: found ? 'WideGlide: open the video panel'
    : 'WideGlide found no video here. Start a video, or reload the page if you just installed it.' });
});
