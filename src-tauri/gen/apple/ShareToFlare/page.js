// Safari runs this in the page that the user shares. It hands over the text that
// is on the screen anyway, so nothing has to open the link again.
var ExtensionPreprocessingJS = {
  run: function (parameters) {
    var selected = String(window.getSelection() || "");
    var text = selected.trim() || (document.body ? document.body.innerText : "");
    parameters.completionFunction({
      text: text.slice(0, 40000),
      more: text.length > 40000,
    });
  },
};
