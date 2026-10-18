// The panel owns requests, so service-worker suspension cannot interrupt chat.
chrome.sidePanel
  .setPanelBehavior({ openPanelOnActionClick: true })
  .catch(console.error);
