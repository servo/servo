const isHTMLDocument = document.contentType == "text/html";

const elements = {
  "HTML div": () => document.createElementNS(NSURI_HTML, "div"),
  "SVG g": () => document.createElementNS(NSURI_SVG, "g"),
  "MathML mrow": () => document.createElementNS(NSURI_MATHML, "mrow"),
};

const setters = {
  "setAttribute": (element, name, value) => element.setAttribute(name, value),
  "setAttributeNS": (element, name, value) => element.setAttributeNS(null, name, value),
  "setAttributeNode": (element, name, value) => {
    const attr = document.createAttributeNS(null, name);
    attr.value = value;
    element.setAttributeNode(attr);
  },
  "setAttributeNodeNS": (element, name, value) => {
    const attr = document.createAttributeNS(null, name);
    attr.value = value;
    element.setAttributeNodeNS(attr);
  },
};

for (const [elementName, createElement] of Object.entries(elements)) {
  for (const [setterName, set] of Object.entries(setters)) {
    test(t => {
      const element = createElement();
      assert_throws_js(TypeError, _ => set(element, "onclick", "2+2"));
      assert_false(element.hasAttribute("onclick"));
    }, `${elementName}: ${setterName}("onclick") is blocked.`);

    const lowercased = isHTMLDocument && elementName == "HTML div" && setterName == "setAttribute";
    test(t => {
      const element = createElement();
      if (lowercased) {
        assert_throws_js(TypeError, _ => set(element, "onClick", "2+2"));
        assert_false(element.hasAttribute("onclick"));
        return;
      }
      set(element, "onClick", "2+2");
      assert_equals(element.attributes.length, 1);
      assert_equals(element.attributes[0].localName, "onClick");
      assert_equals(element.attributes[0].value, "2+2");
    }, `${elementName}: ${setterName}("onClick") is ${lowercased ? "blocked" : "not blocked"}.`);
  }
}

test(t => {
  const element = document.createElementNS(NSURI_HTML, "div");
  const attr = document.createAttribute("onClick");
  attr.value = "2+2";
  if (isHTMLDocument) {
    assert_equals(attr.localName, "onclick");
    assert_throws_js(TypeError, _ => element.setAttributeNode(attr));
    assert_false(element.hasAttribute("onclick"));
    return;
  }
  assert_equals(attr.localName, "onClick");
  element.setAttributeNode(attr);
  assert_equals(element.attributes.length, 1);
  assert_equals(element.attributes[0].localName, "onClick");
}, `HTML div: setAttributeNode() with an Attr from createAttribute("onClick") is ${isHTMLDocument ? "blocked" : "not blocked"}.`);
