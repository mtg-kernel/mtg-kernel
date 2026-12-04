/* Redirect legacy root Decision Studio links (?game=... or #game=...) to ./studio/
 * while leaving live homepage share links (?g=...) untouched. */
(function () {
  var search = window.location.search || "";
  var hash = window.location.hash || "";
  var hasQueryGame = new URLSearchParams(search).has("game");
  var rawHash = hash.charAt(0) === "#" ? hash.slice(1) : hash;
  var hashParams = new URLSearchParams(rawHash.charAt(0) === "?" ? rawHash.slice(1) : rawHash);
  var hasHashGame = hashParams.has("game");
  if (hasQueryGame || hasHashGame) {
    var dest = new URL("./studio/", window.location.href);
    dest.search = search;
    dest.hash = hash;
    window.location.replace(dest.href);
  }
})();
