const XHTML_NS = 'http://www.w3.org/1999/xhtml';
const SVG_NS = 'http://www.w3.org/2000/svg';
const XML_NS = 'http://www.w3.org/XML/1998/namespace';

function parseXML(source) {
  return new DOMParser().parseFromString(source, 'application/xml');
}

function transform(xml, body, outputDoc = document, topLevel = '') {
  const xsl = `<xsl:stylesheet version="1.0"
      xmlns:xsl="http://www.w3.org/1999/XSL/Transform"
      xmlns:h="${XHTML_NS}"
      xmlns:svg="${SVG_NS}">
    ${topLevel}
    <xsl:template match="/">${body}</xsl:template>
  </xsl:stylesheet>`;
  const processor = new XSLTProcessor();
  processor.importStylesheet(parseXML(xsl));
  return processor.transformToFragment(parseXML(xml), outputDoc);
}

test(() => {
  const tags = [
    'style',
    'xmp',
    'iframe',
    'noembed',
    'noframes',
    'script',
    'plaintext',
    'title',
    'textarea',
    'noscript',
  ];
  for (const tag of tags) {
    const frag =
        transform(`<r>a&lt;/${tag}&gt;<img/></r>`,
                  `<${tag}><xsl:copy-of select="/r/node()"/></${tag}>`);
    assert_not_equals(frag, null, tag);
    const el = frag.firstChild;
    assert_equals(el.namespaceURI, XHTML_NS, tag);
    assert_equals(el.childNodes.length, 1, tag);
    assert_equals(el.textContent, `a</${tag}><img>`, tag);
    assert_equals(frag.querySelector('img'), null, tag);
  }
}, 'Raw-text, RCDATA, and noscript elements do not break out or parse child elements');

test(() => {
  const xml = '<r>a{}&lt;/style&gt;&lt;img/&gt;</r>';
  const body = `<html><head><meta/></head><body>
    <style><xsl:value-of select="/r"/></style>
    <xsl:comment>&gt;&lt;img/&gt;</xsl:comment>
    <xsl:processing-instruction name="pi">&gt;&lt;img/&gt;</xsl:processing-instruction>
  </body></html>`;
  const xmlDoc = document.implementation.createDocument(null, '');
  for (const target of [document, xmlDoc]) {
    const frag = transform(xml, body, target);
    assert_equals(frag.querySelector('html,head,body,img'), null);
    assert_equals(frag.childNodes.length, 3);
    assert_equals(frag.querySelector('style').textContent, 'a{}</style><img/>');
    assert_equals(frag.lastChild.nodeType, Node.COMMENT_NODE);
    assert_equals(frag.lastChild.nodeValue, '><img/>');
  }

  const xmlFrag = transform('<r/>', '<Foo/>', xmlDoc);
  assert_equals(xmlFrag.firstChild.localName, 'Foo');
  assert_equals(xmlFrag.firstChild.namespaceURI, null);
}, 'Implicit HTML root skips wrappers and handles comments/PIs; non-HTML XML targets stay XML');

test(() => {
  const frag = transform('<r/>', `
    <noscript><meta http-equiv="refresh" content="0"/></noscript>
    <textarea>A &amp; B <b>x</b></textarea>
    <style>.a &gt; .b{}<xsl:comment>c</xsl:comment></style>
    <TEXTAREA xmlns="${XHTML_NS}"><b/></TEXTAREA>
    <frameset><p/></frameset>
    <FRAME xmlns="${XHTML_NS}"/>`);
  assert_equals(frag.querySelector('meta,b,p,frameset,frame'), null);
  const elements = Array.from(frag.children);
  assert_equals(elements.length, 4);
  assert_equals(elements[0].textContent,
                '<meta http-equiv="refresh" content="0">');
  assert_equals(elements[1].textContent, 'A & B <b>x</b>');
  assert_equals(elements[2].textContent, '.a > .b{}<!--c-->');
  assert_equals(elements[3].textContent, '<b></b>');

  const detachedDoc = document.implementation.createHTMLDocument('d');
  const noscriptLive =
      transform('<r/>', '<noscript><b/></noscript>', detachedDoc);
  assert_not_equals(noscriptLive.querySelector('noscript > b'), null);
}, 'Inert children serialize as text, frameset/frame drop, and noscript is live without scripting');

test(() => {
  const frag = transform('<r/>', `
    <svg:svg viewBox="0 0 10 10" xml:lang="en"/>
    <DIV ID="1" id="2"/>
    <table id="t1"><tr/><xsl:text> \n </xsl:text><xsl:comment>m</xsl:comment><tr/>sep</table>
    <table id="t2"><tr/><tfoot/><tr/></table>
    <table xmlns="urn:custom"><tr/></table>
    <html><body><body xmlns="urn:custom">kept</body></body></html>
    <TEMPLATE xmlns="${XHTML_NS}"><i/></TEMPLATE>
    <div id="doe">A<xsl:processing-instruction name="p"/><xsl:text disable-output-escaping="yes">&lt;br&gt;</xsl:text>B</div>`);

  const children = Array.from(frag.children);
  assert_equals(children[0].namespaceURI, SVG_NS);
  assert_equals(children[0].prefix, 'svg');
  assert_equals(children[0].getAttribute('viewBox'), '0 0 10 10');
  assert_equals(children[0].getAttributeNS(XML_NS, 'lang'), 'en');

  assert_equals(children[1].localName, 'div');
  assert_equals(children[1].attributes.length, 1);
  assert_equals(children[1].getAttribute('id'), '1');

  const t1 = frag.querySelector('#t1');
  assert_equals(t1.childNodes.length, 2);
  assert_equals(frag.querySelectorAll('#t1 > tbody > tr').length, 2);
  assert_equals(t1.lastChild.textContent, 'sep');
  assert_equals(frag.querySelectorAll('#t2 > tbody').length, 2);

  assert_equals(children[4].firstChild.localName, 'tr');
  assert_equals(children[5].namespaceURI, 'urn:custom');

  const tmpl = frag.querySelector('template');
  assert_equals(tmpl.childNodes.length, 0);
  assert_not_equals(tmpl.content.querySelector('i'), null);

  const doe = frag.querySelector('#doe');
  assert_equals(doe.textContent, 'A<br>B');
  assert_equals(doe.childNodes.length, 1);
}, 'Namespaces, attribute dedup, implicit tbody, template, and disable-output-escaping');

test(() => {
  const frag =
      transform('<r/>', '<span/>', document,
                '<xsl:import href="resources/import-xml-method.xsl"/>');
  assert_equals(frag.firstChild.namespaceURI, null);
}, 'Imported stylesheet <xsl:output method="xml"/> is honored');

test(() => {
  window._xsltLog = [];
  const host = document.createElement('div');
  document.body.appendChild(host);
  try {
    const frag = transform('<r/>', `
      <body onload="window._xsltLog.push('body')"/>
      <script>window._xsltLog.push('html');</script>
      <h:script>window._xsltLog.push('prefixed');</h:script>
      <svg:svg><svg:script>window._xsltLog.push('svg');</svg:script></svg:svg>`);
    assert_equals(frag.querySelector('body'), null);
    assert_equals(window.onload, null);
    assert_array_equals(window._xsltLog, []);
    host.appendChild(frag);
    assert_array_equals(window._xsltLog, ['html', 'prefixed']);
  } finally {
    host.remove();
    delete window._xsltLog;
  }

  window._reProc = new XSLTProcessor();
  window._reProc.importStylesheet(parseXML(`<xsl:stylesheet version="1.0"
      xmlns:xsl="http://www.w3.org/1999/XSL/Transform"
      xmlns:svg="${SVG_NS}"><xsl:template match="/">
    <xsl:choose><xsl:when test="/o">
      <svg:svg><svg:svg onload="
        this.parentNode.parentNode.appendChild(document.createTextNode('m-'));
        window._reInner = window._reProc.transformToFragment(
            new DOMParser().parseFromString('&lt;i/&gt;', 'application/xml'),
            document).textContent;
      "/></svg:svg><xsl:text>t</xsl:text>
    </xsl:when><xsl:otherwise><span>in</span></xsl:otherwise></xsl:choose>
  </xsl:template></xsl:stylesheet>`));
  try {
    const out = window._reProc.transformToFragment(parseXML('<o/>'), document);
    assert_equals(window._reInner, 'in');
    assert_equals(out.childNodes[1].data, 'm-t');
  } finally {
    delete window._reProc;
    delete window._reInner;
  }
}, 'HTML script runs on insertion, SVG script stays inert, and re-entrant svg onload succeeds');
