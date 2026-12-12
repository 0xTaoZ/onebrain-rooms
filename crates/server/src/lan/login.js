(function () {
  // A QR code from the desktop app opens this page as /#pair=<code>. Take
  // the code out of the address bar right away, then sign in with it.
  var match = /^#pair=([0-9a-f]{64})$/.exec(location.hash);
  if (!match) return;
  history.replaceState(null, "", location.pathname + location.search);
  var input = document.getElementById("secret");
  input.value = match[1];
  input.form.submit();
})();
