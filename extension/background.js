// The panel owns requests, so service-worker suspension cannot interrupt chat.
//
// Chrome can open the panel by itself on a toolbar click, but it then gives the
// extension no access to the tab, so no website could ever be attached. Opening
// it here makes the click an ordinary one, which grants `activeTab`. Chrome
// remembers the setting, so an earlier version's has to be turned off.
chrome.sidePanel
  .setPanelBehavior({ openPanelOnActionClick: false })
  .catch(console.error);
chrome.action.onClicked.addListener((tab) => {
  // Before anything asynchronous: this needs the click. An open panel stays.
  chrome.sidePanel.open({ windowId: tab.windowId }).catch(console.error);
});
