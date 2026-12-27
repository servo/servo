from tests.support.classic.asserts import assert_success
from . import execute_script

# Tentative: the spec doesn't say whether a remote end can add properties to the global object. Page script can find and
# change any property there, including one with a symbol as its name, so this expects none.


def test_script_commands_add_no_global_properties(session, inline):
    session.url = inline("<p>paragraph</p><script>window.keysAtLoad = Reflect.ownKeys(window);</script>")

    # Commands that make the remote end keep something for the page, such as element references.
    element = assert_success(execute_script(session, "return document.querySelector('p');"))
    assert_success(execute_script(session, "return arguments[0];", [element]))
    assert_success(session.transport.send(
        "POST", "/session/{session_id}/execute/async".format(**vars(session)),
        {"script": "arguments[0](document.body);", "args": []}))

    added = assert_success(execute_script(
        session, "return Reflect.ownKeys(window).filter(key => key !== 'keysAtLoad' && !window.keysAtLoad.includes(key)).map(String);"))
    assert added == []
