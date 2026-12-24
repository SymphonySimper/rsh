// Teaches the highlighter about rsh, whose code looks like Rust.
// mdBook has version 10 of highlight.js, where the language comes first.
(() => {
  hljs.registerLanguage("rsh", () => ({
    keywords: {
      keyword:
        "let mut fn struct enum if else match for in while loop break continue return",
      literal: "true false None Some Ok Err",
      type: "int float bool str path List Option Result Task Error Entry",
    },
    contains: [
      hljs.C_LINE_COMMENT_MODE,
      hljs.QUOTE_STRING_MODE,
      hljs.NUMBER_MODE,
      { className: "meta", begin: /\$\(/ },
      { className: "title", begin: /\b[a-z_]\w*(?=\()/, keywords: "if while match for in return" },
    ],
  }));
  for (const block of document.querySelectorAll("code.language-rsh")) {
    block.className = "language-rsh hljs";
    block.innerHTML = hljs.highlight("rsh", block.textContent, true).value;
  }
})();
