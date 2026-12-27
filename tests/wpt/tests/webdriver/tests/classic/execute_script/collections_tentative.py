import pytest

from tests.support.classic.asserts import assert_success
from . import execute_script

# Tentative: https://w3c.github.io/webdriver/#dfn-clone-an-object clones a collection into "a new Array which length
# property is equal to the result of getting the property length of value", which doesn't say what a length that isn't a
# valid array length gives. These expect ToLength(), as for other array-like objects in ECMAScript, which makes a negative
# length 0.


@pytest.mark.parametrize("script", [
    "arguments.length = -1; return arguments;",
    "return new Proxy([1, 2], { get(target, key) { return key === 'length' ? -1 : target[key]; } });",
], ids=["arguments", "proxy of array"])
def test_negative_length(session, script):
    response = execute_script(session, script)
    assert_success(response, [])
