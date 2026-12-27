import pytest
from webdriver.bidi.modules.script import ContextTarget, ScriptEvaluateResultException

from .. import EXCEPTION_TEXT_VALUES, UNSTRINGIFIABLE_EXCEPTION_VALUES

pytestmark = pytest.mark.asyncio


# Tentative: the specification leaves exceptionDetails.text implementation-defined,
# though clients such as Puppeteer parse it expecting String(exception) ("Name: message").
@pytest.mark.parametrize("expression, expected_text", EXCEPTION_TEXT_VALUES)
async def test_exception_text(bidi_session, top_context, expression, expected_text):
    with pytest.raises(ScriptEvaluateResultException) as exception:
        await bidi_session.script.call_function(
            function_declaration=f"() => {{ throw {expression}; }}",
            target=ContextTarget(top_context["context"]),
            await_promise=False,
        )

    assert exception.value.result["exceptionDetails"]["text"] == expected_text


@pytest.mark.parametrize(
    "expression, expected_text",
    [
        ("new Error('rejected')", "Error: rejected"),
        ("'rejected'", "rejected"),
    ],
)
async def test_rejected_promise_exception_text(
    bidi_session, top_context, expression, expected_text
):
    with pytest.raises(ScriptEvaluateResultException) as exception:
        await bidi_session.script.call_function(
            function_declaration=f"() => Promise.reject({expression})",
            target=ContextTarget(top_context["context"]),
            await_promise=True,
        )

    assert exception.value.result["exceptionDetails"]["text"] == expected_text


async def test_syntax_error_text(bidi_session, top_context):
    with pytest.raises(ScriptEvaluateResultException) as exception:
        await bidi_session.script.call_function(
            function_declaration=")))",
            target=ContextTarget(top_context["context"]),
            await_promise=False,
        )

    assert exception.value.result["exceptionDetails"]["text"].startswith("SyntaxError: ")


@pytest.mark.parametrize("expression", UNSTRINGIFIABLE_EXCEPTION_VALUES)
async def test_unstringifiable_exception_text(bidi_session, top_context, expression):
    with pytest.raises(ScriptEvaluateResultException) as exception:
        await bidi_session.script.call_function(
            function_declaration=f"() => {{ throw {expression}; }}",
            target=ContextTarget(top_context["context"]),
            await_promise=False,
        )

    assert isinstance(exception.value.result["exceptionDetails"]["text"], str)
