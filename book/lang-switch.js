// The link between the English book and its Russian translation (ADR-026), in the menu bar of
// every page. The site holds the English book at its root and the Russian one under `ru/`; a page
// has the same path in both books and its sections the same anchors, so the link leads to the same
// place in the other language.
(function () {
    "use strict";
    if (typeof path_to_root === "undefined") {
        return;
    }
    var russian = document.documentElement.lang === "ru";
    var bookRoot = new URL(path_to_root || "./", window.location.href);
    var page = window.location.href.slice(bookRoot.href.length);
    var target = new URL((russian ? "../" : "ru/") + page, bookRoot);

    var link = document.createElement("a");
    link.href = target.href;
    link.className = "lang-switch";
    link.lang = russian ? "en" : "ru";
    link.hreflang = link.lang;
    // "Russian" in Russian, written as escapes: the repository's code holds no Cyrillic.
    link.textContent = russian ? "English" : "\u0420\u0443\u0441\u0441\u043a\u0438\u0439";
    link.title = russian ? "Read this page in English" : "Read this page in Russian";

    // Follow the reader's place on the page: the anchor of the section they scroll to.
    window.addEventListener("hashchange", function () {
        var here = window.location.href.slice(bookRoot.href.length);
        link.href = new URL((russian ? "../" : "ru/") + here, bookRoot).href;
    });

    var buttons = document.querySelector(".right-buttons");
    if (buttons) {
        buttons.insertBefore(link, buttons.firstChild);
    }
})();
