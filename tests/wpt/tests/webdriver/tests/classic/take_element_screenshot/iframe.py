import pytest

from tests.support.classic.asserts import assert_success
from tests.support.image import png_dimensions

from . import element_dimensions, take_element_screenshot

# Compare the reference and iframe content on the same device-pixel grid.
VIEWPORT_META = '<meta name="viewport" content="width=device-width,initial-scale=1">'

DEFAULT_CONTENT = "<div id='content'>Lorem ipsum dolor sit amet.</div>"

REFERENCE_CONTENT = "<div id='outer'>{}</div>".format(DEFAULT_CONTENT)
REFERENCE_STYLE = """
    <style>
      #outer {
        display: block;
        margin: 0;
        border: 0;
        width: 200px;
        height: 200px;
      }
      #content {
        display: block;
        margin: 0;
        border: 0;
        width: 100px;
        height: 100px;
        background: green;
      }
    </style>
"""

OUTER_IFRAME_STYLE = """
    <style>
      iframe {
        display: block;
        margin: 0;
        border: 0;
        width: 200px;
        height: 200px;
      }
    </style>
"""

INNER_IFRAME_STYLE = """
    <style>
      body {
        margin: 0;
      }
      div {
        display: block;
        margin: 0;
        border: 0;
        width: 100px;
        height: 100px;
        background: green;
      }
    </style>
"""


@pytest.mark.parametrize("domain", ["", "alt"], ids=["same_origin", "cross_origin"])
def test_frame_element(session, inline, iframe, domain):
    # Create a reference element which looks exactly like the frame's content
    session.url = inline(
        VIEWPORT_META + "{0}{1}".format(REFERENCE_STYLE, REFERENCE_CONTENT))

    # Capture the inner content as reference image
    ref_el = session.find.css("#content", all=False)
    ref_screenshot = ref_el.screenshot()
    ref_dimensions = element_dimensions(session, ref_el)

    assert png_dimensions(ref_screenshot) == ref_dimensions

    # Capture the frame's element
    iframe_content = "{0}{1}".format(INNER_IFRAME_STYLE, DEFAULT_CONTENT)
    session.url = inline(VIEWPORT_META + """{0}{1}""".format(
        OUTER_IFRAME_STYLE, iframe(iframe_content, domain=domain)))

    frame = session.find.css("iframe", all=False)
    session.switch_to_frame(frame)
    div = session.find.css("div", all=False)
    div_dimensions = element_dimensions(session, div)
    assert div_dimensions == ref_dimensions

    response = take_element_screenshot(session, div.id)
    div_screenshot = assert_success(response)

    assert png_dimensions(div_screenshot) == ref_dimensions
    assert div_screenshot == ref_screenshot


@pytest.mark.parametrize("domain", ["", "alt"], ids=["same_origin", "cross_origin"])
def test_source_origin(session, inline, iframe, domain):
    # Create a reference element which looks exactly like the iframe
    session.url = inline(
        VIEWPORT_META + "{0}{1}".format(REFERENCE_STYLE, REFERENCE_CONTENT))

    div = session.find.css("div", all=False)
    div_dimensions = element_dimensions(session, div)

    response = take_element_screenshot(session, div.id)
    reference_screenshot = assert_success(response)
    assert png_dimensions(reference_screenshot) == div_dimensions

    iframe_content = "{0}{1}".format(INNER_IFRAME_STYLE, DEFAULT_CONTENT)
    session.url = inline(
        VIEWPORT_META + "{0}{1}".format(
            OUTER_IFRAME_STYLE, iframe(iframe_content, domain=domain)))

    frame_element = session.find.css("iframe", all=False)
    frame_dimensions = element_dimensions(session, frame_element)

    response = take_element_screenshot(session, frame_element.id)
    screenshot = assert_success(response)
    assert png_dimensions(screenshot) == frame_dimensions

    assert screenshot == reference_screenshot


@pytest.mark.parametrize("domain", ["", "alt"], ids=["same_origin", "cross_origin"])
def test_frame_element_zoomed(session, inline, iframe, domain):
    # Use solid colors only, because text is rasterized differently when it is
    # scaled by the CSS zoom instead of the device pixel ratio.
    quadrants = """
        <style>body { margin: 0; }</style>
        <div id="quadrants" style="display: grid; width: 200px; grid-template: 100px 100px / 100px 100px">
          <div style="background: red"></div>
          <div style="background: lime"></div>
          <div style="background: blue"></div>
          <div style="background: yellow"></div>
        </div>
    """

    session.url = inline(f"<div style='zoom: 2'>{quadrants}</div>")

    reference_element = session.find.css("#quadrants", all=False)
    reference_dimensions = element_dimensions(session, reference_element)
    response = take_element_screenshot(session, reference_element.id)
    reference_screenshot = assert_success(response)
    assert png_dimensions(reference_screenshot) == reference_dimensions

    session.url = inline(
        f"{OUTER_IFRAME_STYLE}<div style='zoom: 2'>"
        f"{iframe(quadrants, domain=domain)}</div>"
    )

    frame = session.find.css("iframe", all=False)
    session.switch_to_frame(frame)
    element = session.find.css("#quadrants", all=False)
    assert element_dimensions(session, element) == reference_dimensions

    response = take_element_screenshot(session, element.id)
    screenshot = assert_success(response)

    assert png_dimensions(screenshot) == reference_dimensions
    assert screenshot == reference_screenshot
