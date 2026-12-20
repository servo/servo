// Helper for testing the `Referer` header sent for CSS subresource requests
// (images, fonts, SVG resources, and `@import`).
//
// Document referrer policy setup (executed when this script is loaded):
// The `document-referrer-policy` query parameter specifies the referrer policy
// to set on the document:
// - If omitted or `'default'`, no `<meta name="referrer">` element is inserted,
//   so the document uses its default referrer policy.
// - Otherwise, `<meta name="referrer" content="<value>">` is appended to
//   `document.head` to set the document's referrer policy to `<value>`.
//
// Prerequisites (must be loaded before this script):
// - `/resources/testharness.js`
// - `/common/utils.js`
// - `/common/get-host-info.sub.js`
// - `/common/security-features/resources/common.sub.js`

// Returns the `document-referrer-policy` query parameter value (the referrer
// policy to set on the document, or `'default'`), or `null` if omitted.
function documentReferrerPolicyParam() {
  return new URLSearchParams(location.search).get('document-referrer-policy');
}

{
  const policy = documentReferrerPolicyParam();
  if (policy !== null && policy !== 'default') {
    const meta = document.createElement('meta');
    meta.name = 'referrer';
    meta.content = policy;
    document.head.appendChild(meta);
  }
}

// Returns a description of `referrer` relative to `referrer_source` (the
// expected unstripped referrer URL) without per-run random tokens, so that
// failure messages remain stable across runs.
function describeReferrer(referrer, referrer_source, stylesheet) {
  if (referrer === undefined) {
    return 'no referrer';
  }
  if (referrer === referrer_source) {
    return 'the full URL';
  }
  if (referrer === new URL(referrer_source).origin + '/') {
    return 'the origin';
  }
  if (stylesheet === 'external') {
    const document_url = location.href.split('#')[0];
    if (referrer === document_url) {
      return 'the document URL (instead of the style sheet URL)';
    }
    if (referrer === location.origin + '/') {
      return 'the document origin (instead of the style sheet origin)';
    }
  }
  return 'an unexpected referrer: ' + referrer;
}

function loadStyleSheet(href) {
  return new Promise((resolve, reject) => {
    const link = document.createElement('link');
    link.rel = 'stylesheet';
    link.href = href;
    link.onload = resolve;
    link.onerror = () => reject(new Error('Failed to load the style sheet'));
    document.head.appendChild(link);
  });
}

// Runs a `promise_test` that builds and loads a style sheet with a CSS
// subresource specified by the arguments, waits and checks the `Referer` header
// for the CSS subresource request.
function testCssSubresourceReferrer({
  // Where the CSS is placed:
  // - `'external'`: a `<link rel="stylesheet">`
  // - `'inline'`: a `<style>` element
  // - `'style-attribute'`: an element's `style` attribute
  stylesheet,

  // For `stylesheet === 'external'`: the `Referrer-Policy` response header
  // value for the external style sheet, or `undefined` to serve the style sheet
  // without a `Referrer-Policy` header. Ignored when `stylesheet !==
  // 'external'`.
  stylesheet_referrer_policy,

  // The CSS subresource type to request: `'image'`, `'font'`, `'svg'`, or
  // `'import'`. (For `stylesheet === 'style-attribute'`, callers MUST pass
  // `'image'` or `'svg'`.)
  subresource,

  // For `subresource === 'svg'`: the CSS property referencing the SVG resource.
  svg_property = 'filter',

  // Whether the subresource URL is `'same-origin'` or `'cross-origin'` with the
  // referrer URL (NOT necessarily with the document's origin):
  // - If `target === 'same-origin'`: both the style sheet (if `'external'`) and
  //   the CSS subresource are served from the document's origin.
  // - If `target === 'cross-origin'`:
  //   - For `stylesheet === 'external'`: the referrer is the style sheet URL.
  //     The external style sheet (served by `stylesheet.py` in this directory)
  //     is served from a cross-origin origin, while the CSS subresource is
  //     served from the document's origin. Thus the subresource is cross-origin
  //     with its referrer (the style sheet), while remaining same-origin with
  //     the fetch client (the document) as required by `'same-origin'`-mode
  //     fetches such as SVG resource requests without `cross-origin()`.
  //   - Otherwise: the referrer is the document URL, and the CSS subresource is
  //     served from a cross-origin origin.
  target,

  // Request URL modifiers in `url()`, if any.
  modifiers = '',

  // The expected `Referer` header: `'no referrer'`, `'the origin'`, or
  // `'the full URL'` (of the referrer).
  expected,
}) {
  const stylesheet_description = {
    'external': stylesheet_referrer_policy === undefined ?
        'an external style sheet without a Referrer-Policy header' :
        `an external style sheet with Referrer-Policy: ${
            stylesheet_referrer_policy}`,
    'inline': 'a <style> element',
    'style-attribute': 'a style attribute',
  }[stylesheet];
  const document_policy_param = documentReferrerPolicyParam();
  const document_policy_description =
      document_policy_param === null || document_policy_param === 'default' ?
      'the default' :
      document_policy_param;
  const description = [
    `${target} ${subresource === 'svg' ? `SVG ${svg_property}` : subresource}`,
    `in ${stylesheet_description}`,
    modifiers ? `with ${modifiers}` : 'without modifiers',
    `in a document with ${document_policy_description}`,
    `referrer policy sends ${expected}`,
  ].join(' ');

  promise_test(async t => {
    // Wait for `document.body`.
    if (document.readyState === 'loading') {
      await new Promise(resolve => {
        document.addEventListener('DOMContentLoaded', resolve, {once: true});
      });
    }
    const id = token();
    const cross_origin = get_host_info().HTTP_REMOTE_ORIGIN;
    let stylesheet_origin;
    let subresource_origin;
    if (stylesheet === 'external') {
      stylesheet_origin =
          target === 'cross-origin' ? cross_origin : location.origin;
      subresource_origin = location.origin;
    } else {
      subresource_origin =
          target === 'cross-origin' ? cross_origin : location.origin;
    }

    const handler = {
      'image': 'image.py',
      'font': 'font.py',
      'svg': 'svg.py',
      'import': 'stylesheet.py',
    }[subresource];
    const subresource_url = new URL(
        `/common/security-features/subresource/${handler}`, subresource_origin);
    subresource_url.searchParams.set('id', id);
    if (subresource === 'import') {
      subresource_url.searchParams.set('type', 'stylesheet-only');
    }
    const url = `url("${subresource_url.href}${
        subresource === 'svg' ? '#target' : ''}" ${modifiers})`;

    // The element that uses the subresource.
    let element;
    if (subresource === 'svg') {
      const svg_ns = 'http://www.w3.org/2000/svg';
      const svg = document.createElementNS(svg_ns, 'svg');
      element = document.createElementNS(svg_ns, 'path');
      element.setAttribute('d', 'M 50,5 95,100 5,100 z');
      svg.appendChild(element);
      document.body.appendChild(svg);
    } else if (subresource !== 'import') {
      element = document.createElement('div');
      element.textContent = 'X';
      document.body.appendChild(element);
    }
    const target_class = `target-${id}`;
    element?.classList.add(target_class);

    const declarations = {
      'image': `width: 100px; height: 100px; background-image: ${url};`,
      'font': `font-family: "font-${id}";`,
      'svg': `${svg_property}: ${url};`,
    }[subresource];
    let css = '';
    if (subresource === 'import') {
      css = `@import ${url};`;
    } else {
      if (subresource === 'font') {
        css = `@font-face { font-family: "font-${id}"; src: ${url}; } `;
      }
      css += `.${target_class} { ${declarations} }`;
    }

    let referrer_source = location.href.split('#')[0];
    if (stylesheet === 'external') {
      const css_url =
          new URL('/referrer-policy/css-integration/resources/stylesheet.py',
                  stylesheet_origin);
      css_url.searchParams.set('css', css);
      if (stylesheet_referrer_policy !== undefined) {
        css_url.searchParams.set('referrer-policy', stylesheet_referrer_policy);
      }
      referrer_source = css_url.href;
      await loadStyleSheet(css_url.href);
    } else if (stylesheet === 'inline') {
      const style = document.createElement('style');
      style.textContent = css;
      document.head.appendChild(style);
    } else {
      assert_true(
          ['image', 'svg'].includes(subresource),
          'Only images and SVG resources are tested in a style attribute');
      element.setAttribute('style', declarations);
    }

    const report =
        await waitForReport(t, `${subresource_url.href}&report-headers`);
    assert_own_property(report, 'headers');
    assert_equals(
        describeReferrer(report.referrer, referrer_source, stylesheet),
        expected);
  }, description);
}
