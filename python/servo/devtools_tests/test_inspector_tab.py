# Copyright 2013 The Servo Project Developers. See the COPYRIGHT
# file at the top-level directory of this distribution.
#
# Licensed under the Apache License, Version 2.0 <LICENSE-APACHE or
# http://www.apache.org/licenses/LICENSE-2.0> or the MIT license
# <LICENSE-MIT or http://opensource.org/licenses/MIT>, at your
# option. This file may not be copied, modified, or distributed
# except according to those terms.

from __future__ import annotations

import socket
import time
from concurrent.futures import Future
from typing import Any, Optional

from geckordp.actors.events import Events
from geckordp.actors.inspector import InspectorActor
from geckordp.actors.node import NodeActor
from geckordp.actors.resources import Resources
from geckordp.actors.string import StringActor
from geckordp.actors.targets.window_global import WindowGlobalActor
from geckordp.actors.walker import WalkerActor
from geckordp.actors.watcher import WatcherActor
from geckordp.actors.web_console import WebConsoleActor

from .utils import Devtools


class TestInspectorTab:
    def test_inspector_event_listeners(self, run_servoshell, web_server_urls):
        run_servoshell(url=f"{web_server_urls[0]}/inspector/event_listeners.html")
        with Devtools.connect() as devtools:
            inspector = InspectorActor(devtools.client, devtools.targets[0]["inspectorActor"])
            walker = WalkerActor(devtools.client, inspector.get_walker()["actor"])
            document_element = walker.document_element("")["actor"]

            button = walker.query_selector(document_element, "button")["node"]
            span = walker.query_selector(document_element, "span")["node"]
            div = walker.query_selector(document_element, "div")["node"]

            def assert_event_listeners(node: dict, expected_listeners: Optional[Any], devtools: Devtools):
                if expected_listeners is None:
                    assert not node["hasEventListeners"]
                    return

                assert node["hasEventListeners"]
                node_actor = NodeActor(devtools.client, node["actor"])
                event_listener_info = node_actor.get_event_listener_info()
                actual = [{"type": e["type"], "capturing": e["capturing"]} for e in event_listener_info]
                assert actual == expected_listeners

            assert_event_listeners(button, [{"type": "click", "capturing": False}], devtools)
            assert_event_listeners(span, [{"type": "hover", "capturing": True}], devtools)
            assert_event_listeners(div, None, devtools)

    def test_inspector_css_database_includes_shorthands(self, run_servoshell, web_server_urls):
        run_servoshell(url=f"{web_server_urls[0]}/inspector/demo_dom.html")
        with Devtools.connect() as devtools:
            css_properties = devtools.targets[0]["cssPropertiesActor"]

            reply = devtools.client.send_receive(
                {
                    "to": css_properties,
                    "type": "getCSSDatabase",
                },
            )

            properties = reply["properties"]

            # Assert that shorthands are present
            assert "padding" in properties

            # Assert that a shorthand lists its longhands
            assert properties["padding"]["subproperties"] == [
                "padding-top",
                "padding-right",
                "padding-bottom",
                "padding-left",
            ]

            # Assert that longhands are still present
            assert properties["padding-top"]["subproperties"] == ["padding-top"]

    def test_inspector_css_database_includes_supports_and_values(self, run_servoshell, web_server_urls):
        run_servoshell(url=f"{web_server_urls[0]}/inspector/demo_dom.html")
        with Devtools.connect() as devtools:
            css_properties = devtools.targets[0]["cssPropertiesActor"]

            reply = devtools.client.send_receive(
                {
                    "to": css_properties,
                    "type": "getCSSDatabase",
                }
            )

            properties = reply["properties"]

            # Assert that color supports the color type
            assert "color" in properties["color"]["supports"]

            # Assert that padding doesnot support any special types
            assert properties["padding"]["supports"] == []

            # Assert that timing function is supported
            assert "timing-function" in properties["transition-timing-function"]["supports"]

            # Assert that color values start with the COLOR marker
            assert properties["color"]["values"][0] == "COLOR"

            # Assert that display includes its completion keywords
            assert "block" in properties["display"]["values"]
            assert "inherit" in properties["display"]["values"]

    def test_inspector_attribute_modifications_affect_dom(self, run_servoshell, web_server_urls):
        run_servoshell(url=f"{web_server_urls[0]}/inspector/demo_dom.html")
        with Devtools.connect() as devtools:
            inspector = InspectorActor(devtools.client, devtools.targets[0]["inspectorActor"])
            walker = WalkerActor(devtools.client, inspector.get_walker()["actor"])
            document_element = walker.document_element("")["actor"]
            body = walker.query_selector(document_element, "body")["node"]["actor"]

            mutation_result = Future()

            async def on_new_mutations(data):
                mutation_result.set_result(data)

            devtools.client.add_event_listener(
                inspector.get_walker()["actor"], Events.Walker.NEW_MUTATIONS, on_new_mutations
            )

            # Assert that the initial state is correct
            first_child = walker.children(body)[0]
            assert first_child["attrs"] == [{"name": "foo", "value": "bar"}]

            # Modify the nodes attribute
            NodeActor(devtools.client, first_child["actor"]).modify_attributes(
                [{"attributeName": "foo", "newValue": "baz"}]
            )

            # Wait for the mutation notification to arrive
            mutation_result.result(1)

            # Assert that the notification is correct
            assert walker.get_mutations(False) == [
                {"attributeName": "foo", "newValue": "baz", "type": "attributes", "target": first_child["actor"]}
            ]

            # Assert that the new DOM state is correct
            assert walker.children(body)[0]["attrs"] == [{"name": "foo", "value": "baz"}]

    def test_inspector_get_background_color(self, run_servoshell, web_server_urls):
        run_servoshell(url=f"{web_server_urls[0]}/inspector/rules.html")
        with Devtools.connect() as devtools:
            inspector = InspectorActor(devtools.client, devtools.targets[0]["inspectorActor"])
            walker = WalkerActor(devtools.client, inspector.get_walker()["actor"])
            document_element = walker.document_element("")["actor"]
            body = NodeActor(devtools.client, walker.query_selector(document_element, "body")["node"]["actor"])
            div = NodeActor(devtools.client, walker.query_selector(document_element, "div")["node"]["actor"])

            # Get background color of the div
            reply = div.get_background_color()

            # Assert that div's own yellow background color is returned
            assert reply == [255, 255, 0, 1]

            # Get the background color of the body
            body_reply = body.get_background_color()

            # Assert that white is returned when no non transparent background is found
            assert body_reply == [255, 255, 255, 1]

    def test_inspector_get_unique_selector(self, run_servoshell, web_server_urls):
        run_servoshell(url=f"{web_server_urls[0]}/inspector/rules.html")
        with Devtools.connect() as devtools:
            inspector = InspectorActor(devtools.client, devtools.targets[0]["inspectorActor"])
            walker = WalkerActor(devtools.client, inspector.get_walker()["actor"])
            document_element = walker.document_element("")["actor"]
            body = NodeActor(devtools.client, walker.query_selector(document_element, "body")["node"]["actor"])
            div = NodeActor(devtools.client, walker.query_selector(document_element, "div")["node"]["actor"])

            # Assert that the div's id is directly used as its unique selector
            assert div.get_unique_selector() == "#a"

            # Assert body, having no id, get the path from root.
            # No nth-of-type is needed as no sibling with the same tag.
            assert body.get_unique_selector() == "html > body"

    def test_walker_query_selector_css_selector(self, run_servoshell, web_server_urls):
        run_servoshell(url=f"{web_server_urls[0]}/inspector/rules.html")
        with Devtools.connect() as devtools:
            inspector = InspectorActor(devtools.client, devtools.targets[0]["inspectorActor"])
            walker = WalkerActor(devtools.client, inspector.get_walker()["actor"])
            document_element = walker.document_element("")["actor"]

            # Query the div by its id
            reply = walker.query_selector(document_element, "#a")

            # Assert that an id selector finds the div, not just a tag name.
            assert reply["node"]["displayName"] == "div"

            # Assert that the body, is the only new parent between root and div,
            assert [p["displayName"] for p in reply["newParents"]] == ["body"]

    def test_inspector_modifying_id_attribute_doesnt_crash(self, run_servoshell, web_server_urls):
        run_servoshell(url=f"{web_server_urls[0]}/inspector/demo_dom.html")
        with Devtools.connect() as devtools:
            inspector = InspectorActor(devtools.client, devtools.targets[0]["inspectorActor"])
            walker = WalkerActor(devtools.client, inspector.get_walker()["actor"])
            document_element = walker.document_element("")["actor"]
            body = walker.query_selector(document_element, "body")["node"]["actor"]

            mutation_result = Future()

            async def on_new_mutations(data):
                mutation_result.set_result(data)

            devtools.client.add_event_listener(
                inspector.get_walker()["actor"], Events.Walker.NEW_MUTATIONS, on_new_mutations
            )

            # Assert that the initial state is correct
            first_child = walker.children(body)[0]
            assert first_child["attrs"] == [{"name": "foo", "value": "bar"}]

            # Modify the nodes attribute
            NodeActor(devtools.client, first_child["actor"]).modify_attributes(
                [{"attributeName": "id", "newValue": "a"}]
            )

            # Wait for the mutation notification to arrive
            mutation_result.result(1)

            # Assert that the notification is correct
            assert walker.get_mutations(False) == [
                {"attributeName": "id", "newValue": "a", "type": "attributes", "target": first_child["actor"]}
            ]

            # Assert that the new DOM state is correct
            assert walker.children(body)[0]["attrs"] == [{"name": "foo", "value": "bar"}, {"name": "id", "value": "a"}]

            # Assert that element can be found but its new id
            console = WebConsoleActor(devtools.client, devtools.targets[0]["consoleActor"])
            evaluation_result = Future()

            def on_evaluation(data):
                evaluation_result.set_result(data)

            devtools.client.add_event_listener(console.actor_id, Events.WebConsole.EVALUATION_RESULT, on_evaluation)

            console.evaluate_js_async("document.getElementById('a') === document.body.firstElementChild")

            result = evaluation_result.result(1)
            assert result["result"] is True

    def test_inspector_notices_attribute_mutation_from_javascript(self, run_servoshell, web_server_urls):
        run_servoshell(url=f"{web_server_urls[0]}/inspector/demo_dom.html")
        with Devtools.connect() as devtools:
            inspector = InspectorActor(devtools.client, devtools.targets[0]["inspectorActor"])
            walker = WalkerActor(devtools.client, inspector.get_walker()["actor"])
            document_element = walker.document_element("")["actor"]
            console = WebConsoleActor(devtools.client, devtools.targets[0]["consoleActor"])
            body = walker.query_selector(document_element, "body")["node"]["actor"]

            mutation_result = Future()
            evaluation_result = Future()

            async def on_new_mutations(data):
                mutation_result.set_result(data)

            async def on_evaluation_result(data: dict):
                evaluation_result.set_result(data)

            devtools.client.add_event_listener(
                inspector.get_walker()["actor"], Events.Walker.NEW_MUTATIONS, on_new_mutations
            )
            devtools.client.add_event_listener(
                console.actor_id, Events.WebConsole.EVALUATION_RESULT, on_evaluation_result
            )

            # Modify the nodes attribute
            target = walker.children(body)[0]
            console.evaluate_js_async("document.body.firstElementChild.setAttribute('foo', 'baz');")
            evaluation_result.result(1)

            # Wait for the mutation notification to arrive
            mutation_result.result(1)

            # Assert that the notification is correct
            assert walker.get_mutations(False) == [
                {"attributeName": "foo", "newValue": "baz", "type": "attributes", "target": target["actor"]}
            ]

    def test_inspector_doesnt_crash_when_attribute_on_element_it_doesnt_know_about_is_mutated(
        self, run_servoshell, web_server_urls
    ):
        run_servoshell(url=f"{web_server_urls[0]}/inspector/demo_dom.html")
        with Devtools.connect() as devtools:
            inspector = InspectorActor(devtools.client, devtools.targets[0]["inspectorActor"])
            walker = WalkerActor(devtools.client, inspector.get_walker()["actor"])
            console = WebConsoleActor(devtools.client, devtools.targets[0]["consoleActor"])

            did_see_new_mutations = False
            evaluation_result = Future()

            async def on_new_mutations(data):
                nonlocal did_see_new_mutations
                did_see_new_mutations = True

            async def on_evaluation_result(data: dict):
                evaluation_result.set_result(data)

            devtools.client.add_event_listener(
                inspector.get_walker()["actor"], Events.Walker.NEW_MUTATIONS, on_new_mutations
            )
            devtools.client.add_event_listener(
                console.actor_id, Events.WebConsole.EVALUATION_RESULT, on_evaluation_result
            )

            # Modify the nodes attribute
            console.evaluate_js_async("document.body.firstElementChild.setAttribute('foo', 'baz');")
            evaluation_result.result(1)

            # Wait for a bit for unwanted notifications to arrive - we should not get any.
            time.sleep(1)
            assert not did_see_new_mutations
            assert walker.get_mutations(False) == []

    def test_inspector_rules_shows_style_rules_as_authored(self, run_servoshell, web_server_urls):
        run_servoshell(url=f"{web_server_urls[0]}/inspector/rules.html")
        with Devtools.connect() as devtools:
            inspector = InspectorActor(devtools.client, devtools.targets[0]["inspectorActor"])
            walker = WalkerActor(devtools.client, inspector.get_walker()["actor"])

            # Find div whose rules will be inspected
            document = walker.document_element("")["actor"]
            div = walker.query_selector(document, "div")["node"]["actor"]

            # Get the page style actor
            page_style_actor = inspector.get_page_style()["pageStyle"]["actor"]

            # Get the Css rules applied to the div
            response = devtools.client.send_receive({"to": page_style_actor, "type": "getApplied", "node": div})

            # Keep the div's own rules and identify its style attribute and stylesheet rule
            entries = [entry for entry in response["entries"] if "inherited" not in entry]

            style_attribute = next(entry for entry in entries if entry["rule"].get("selectors", []) == [])

            stylesheet_rule = next(entry for entry in entries if entry["rule"].get("selectors", []) == ["#a"])

            style_declarations = [
                (declaration["name"], declaration["value"], declaration["priority"])
                for declaration in style_attribute["rule"]["declarations"]
            ]

            stylesheet_declarations = [
                (declaration["name"], declaration["value"], declaration["priority"])
                for declaration in stylesheet_rule["rule"]["declarations"]
            ]

            # Assert that declarations are kept as authored.
            assert style_declarations == [("background", "yellow", ""), ("color", "blue", "important")]

            assert stylesheet_declarations == [
                ("padding", "20px", ""),
                ("border", "2px solid var(--x)", ""),
                ("color", "red", "important"),
            ]

    def test_walker_observes_new_dom_after_nav(self, run_servoshell, web_server_urls):
        # This tests that the walker actor can correctly recognize a new DOM across distinct
        # pipelines and script threads. It does not exercise the full exchange of messages required
        # for the Firefox toolbox to successfully refresh its inspector panel.

        run_servoshell(url=f"{web_server_urls[0]}/tab/page1.html")
        with Devtools.connect() as devtools:
            target_destroyed = Future()
            target_available = Future()

            def on_target_destroyed(_):
                target_destroyed.set_result(None)

            def on_target_available(data):
                target = data.get("target", {})
                if target.get("url", "").endswith("/tab/page2.html"):
                    target_available.set_result(target)

            devtools.client.add_event_listener(
                devtools.watcher.actor_id,
                Events.Watcher.TARGET_DESTROYED_FORM,
                on_target_destroyed,
            )
            devtools.client.add_event_listener(
                devtools.watcher.actor_id,
                Events.Watcher.TARGET_AVAILABLE_FORM,
                on_target_available,
            )
            devtools.client.send_receive(
                {
                    "to": devtools.tab.actor_id,
                    "type": "navigateTo",
                    # Use a different base URL to test walker across script threads.
                    "url": f"{web_server_urls[1]}/tab/page2.html",
                },
            )
            target_destroyed.result(1)
            new_target = target_available.result(1)

            inspector = InspectorActor(devtools.client, new_target["inspectorActor"])
            walker_info = inspector.get_walker()
            walker = WalkerActor(devtools.client, walker_info["actor"])
            root_node = walker_info["root"]["actor"]

            title_node = walker.query_selector(root_node, "title")
            assert title_node.get("node") is not None
            assert title_node["node"].get("inlineTextChild") is not None
            assert title_node["node"]["inlineTextChild"].get("nodeValue") == "Page 2"

    def test_watcher_returns_same_breakpoint_list_actor_every_time(self, run_servoshell):
        run_servoshell(url="data:text/html,")
        with Devtools.connect() as devtools:
            response1 = devtools.watcher.get_breakpoint_list_actor()
            response2 = devtools.watcher.get_breakpoint_list_actor()
            assert response1["breakpointList"]["actor"] == response2["breakpointList"]["actor"]

    def test_watcher_returns_same_blackboxing_actor_every_time(self, run_servoshell):
        run_servoshell(url="data:text/html,")
        with Devtools.connect() as devtools:
            response1 = devtools.watcher.get_blackboxing_actor()
            response2 = devtools.watcher.get_blackboxing_actor()
            assert response1["blackboxing"]["actor"] == response2["blackboxing"]["actor"]

    def test_inspector_inner_html(self, run_servoshell, web_server_urls):
        run_servoshell(url=f"{web_server_urls[0]}/inspector/event_listeners.html")
        with Devtools.connect() as devtools:
            inspector = InspectorActor(devtools.client, devtools.targets[0]["inspectorActor"])
            walker_info = inspector.get_walker()
            walker = WalkerActor(devtools.client, inspector.get_walker()["actor"])

            root_node = walker_info["root"]["actor"]
            target_node = walker.query_selector(root_node, "button")["node"]["actor"]

            inner_html = walker.inner_html(target_node)
            assert inner_html["initial"] == "Button"

            target_node = walker.query_selector(root_node, "div")["node"]["actor"]
            inner_html = walker.inner_html(target_node)
            string_actor = StringActor(devtools.client, inner_html["actor"])
            assert len(string_actor.substring(0, inner_html["length"])) == inner_html["length"]

    def test_inspector_shadow_root(self, run_servoshell, web_server_urls):
        run_servoshell(url=f"{web_server_urls[0]}/inspector/shadow_root.html")
        with Devtools.connect() as devtools:
            inspector = InspectorActor(devtools.client, devtools.targets[0]["inspectorActor"])
            walker_info = inspector.get_walker()
            walker = WalkerActor(devtools.client, walker_info["actor"])

            root_node = walker_info["root"]["actor"]
            host_node = walker.query_selector(root_node, "div")["node"]["actor"]

            host_children = walker.children(host_node)
            assert host_children[0]["isShadowRoot"] is True

            shadow_root = host_children[0]["actor"]
            shadow_children = walker.children(shadow_root)

            assert any(node["nodeName"] == "B" for node in shadow_children)

    def test_inspector_outer_html(self, run_servoshell, web_server_urls):
        run_servoshell(url=f"{web_server_urls[0]}/inspector/event_listeners.html")
        with Devtools.connect() as devtools:
            inspector = InspectorActor(devtools.client, devtools.targets[0]["inspectorActor"])
            walker_info = inspector.get_walker()
            walker = WalkerActor(devtools.client, inspector.get_walker()["actor"])

            root_node = walker_info["root"]["actor"]
            target_node = walker.query_selector(root_node, "button")["node"]["actor"]

            inner_html = walker.outer_html(target_node)
            assert inner_html["initial"] == "<button>Button</button>"

    def _navigate_to_about_memory_report(self, devtools):
        target_available = Future()

        def on_target_available(data):
            target = data.get("target", {})
            if target.get("url") == "about:memory?report=1" and not target_available.done():
                target_available.set_result(target)

        devtools.client.add_event_listener(
            devtools.watcher.actor_id,
            Events.Watcher.TARGET_AVAILABLE_FORM,
            on_target_available,
        )
        window = WindowGlobalActor(devtools.client, devtools.tab.actor_id)
        window.navigate_to("about:memory?report=1")
        new_target = target_available.result(5)

        inspector = InspectorActor(devtools.client, new_target["inspectorActor"])
        walker_info = inspector.get_walker()
        walker = WalkerActor(devtools.client, walker_info["actor"])
        root_node = walker_info["root"]["actor"]

        mutation_result = Future()

        async def on_new_mutations(data):
            if not mutation_result.done():
                mutation_result.set_result(data)

        devtools.client.add_event_listener(
            walker_info["actor"],
            Events.Walker.NEW_MUTATIONS,
            on_new_mutations,
        )

        reports_div = walker.query_selector(root_node, "div")["node"]
        attrs = {attr["name"]: attr["value"] for attr in reports_div["attrs"]}
        # If the memory report is still in progress when `query_selector` registers `#reports`,
        # wait for the `class` attribute mutation; if it already completed before `query_selector`,
        # `#reports` will already have `class=""` and populated child nodes.
        if attrs.get("class") == "hidden":
            mutation_result.result(10)
            mutations = walker.get_mutations(False)
            assert {
                "attributeName": "class",
                "newValue": "",
                "type": "attributes",
                "target": reports_div["actor"],
            } in mutations

        return walker, reports_div

    def test_about_memory_report_with_connected_client(self, run_servoshell):
        run_servoshell(url="data:text/html,")
        with Devtools.connect() as devtools:
            walker, reports_div = self._navigate_to_about_memory_report(devtools)
            children = walker.children(reports_div["actor"])
            assert len(children) >= 1
            assert children[0]["attrs"] == [{"name": "class", "value": "process"}]

    def test_about_memory_devtools_breakdown(self, run_servoshell, web_server_urls):
        page_url = f"{web_server_urls[0]}/console/log_object.html"
        run_servoshell(url=page_url)
        with Devtools.connect() as devtools:
            initial_inspector = InspectorActor(devtools.client, devtools.targets[0]["inspectorActor"])
            initial_inspector.get_walker()

            devtools.watcher.watch_resources([Resources.CONSOLE_MESSAGE])
            console = WebConsoleActor(devtools.client, devtools.targets[0]["consoleActor"])
            console_logged = Future()

            async def on_resource_available(data):
                for resource in data["array"]:
                    if resource[0] == "console-message" and not console_logged.done():
                        console_logged.set_result(resource[1][0])
                        return

            devtools.client.add_event_listener(
                devtools.targets[0]["actor"],
                Events.Watcher.RESOURCES_AVAILABLE_ARRAY,
                on_resource_available,
            )
            console.evaluate_js_async("log_object();")
            console_logged.result(5)

            walker, reports_div = self._navigate_to_about_memory_report(devtools)
            inner_html = walker.inner_html(reports_div["actor"])
            string_actor = StringActor(devtools.client, inner_html["actor"])
            report_html = string_actor.substring(0, inner_html["length"])

            assert "-- devtools</summary>" in report_html
            assert "-- registry</div>" in report_html
            assert "-- server</div>" in report_html
            assert "-- browsing-context(1)</summary>" in report_html
            assert f"-- global({page_url}, pipeline=" in report_html
            assert "-- global(about:memory?report=1, pipeline=" in report_html
            for category in ("console", "inspector", "network", "objects", "sources", "target"):
                assert f"-- {category}</div>" in report_html

    def test_client_disconnect_purges_session_actors_and_preserves_console_cache(self, run_servoshell):
        run_servoshell(url="data:text/html,<script>console.log({ preConnect: 42 });</script>")

        # Session 1: verify pre-connect console log is replayed and inspect DOM.
        with Devtools.connect() as devtools:
            first_console_msg: Future[dict[str, Any]] = Future()

            async def on_first_resource(data):
                for resource in data["array"]:
                    if resource[0] == "console-message" and resource[1] and not first_console_msg.done():
                        first_console_msg.set_result(resource[1][0])
                        return

            devtools.client.add_event_listener(
                devtools.targets[0]["actor"],
                Events.Watcher.RESOURCES_AVAILABLE_ARRAY,
                on_first_resource,
            )
            devtools.watcher.watch_resources([Resources.CONSOLE_MESSAGE])
            msg = first_console_msg.result(5)
            first_object_actor = msg["arguments"][0]["actor"]
            assert first_object_actor

            inspector = InspectorActor(devtools.client, devtools.targets[0]["inspectorActor"])
            walker_info = inspector.get_walker()
            walker = WalkerActor(devtools.client, walker_info["actor"])
            first_node_actor = walker.query_selector(walker_info["root"]["actor"], "script")["node"]["actor"]
            assert first_node_actor
            first_client = devtools.client

        # geckordp's RDPClient.disconnect() cancels its read task and stops its
        # asyncio loop without closing the underlying socket, so shut down the
        # socket directly to send TCP EOF and trigger ClientExited on the server.
        writer = getattr(first_client, "_RDPClient__writer", None)
        if writer is not None:
            sock = writer.get_extra_info("socket")
            if sock is not None:
                sock.shutdown(socket.SHUT_RDWR)
            writer.close()

        # Give the server a moment to process EOF and run ClientExited cleanup.
        time.sleep(0.2)

        # Session 2: verify old session actors were purged, cached console message
        # replays with a fresh ObjectActor, and DOM inspection works cleanly.
        with Devtools.connect() as devtools:
            stale_object_reply = devtools.client.send_receive(
                {"to": first_object_actor, "type": "enumProperties"},
            )
            assert stale_object_reply.get("error") == "noSuchActor"

            stale_node_reply = devtools.client.send_receive(
                {"to": first_node_actor, "type": "getUniqueSelector"},
            )
            assert stale_node_reply.get("error") == "noSuchActor"

            second_console_msg: Future[dict[str, Any]] = Future()

            async def on_second_resource(data):
                for resource in data["array"]:
                    if resource[0] == "console-message" and resource[1] and not second_console_msg.done():
                        second_console_msg.set_result(resource[1][0])
                        return

            devtools.client.add_event_listener(
                devtools.targets[0]["actor"],
                Events.Watcher.RESOURCES_AVAILABLE_ARRAY,
                on_second_resource,
            )
            devtools.watcher.watch_resources([Resources.CONSOLE_MESSAGE])
            msg = second_console_msg.result(5)
            second_object_actor = msg["arguments"][0]["actor"]
            assert second_object_actor
            assert second_object_actor != first_object_actor

            props_reply = devtools.client.send_receive(
                {"to": second_object_actor, "type": "enumProperties"},
            )
            assert "iterator" in props_reply

            inspector = InspectorActor(devtools.client, devtools.targets[0]["inspectorActor"])
            walker_info = inspector.get_walker()
            walker = WalkerActor(devtools.client, walker_info["actor"])
            second_node_actor = walker.query_selector(walker_info["root"]["actor"], "script")["node"]["actor"]
            assert second_node_actor
            assert second_node_actor != first_node_actor

    def test_iframe_removal_evicts_browsing_context_and_pipeline_actors(self, run_servoshell):
        iframe_url = "data:text/html,<script>console.log('iframe-evict-test');</script>"
        run_servoshell(
            url=(
                f"data:text/html,<iframe id='f' src=\"{iframe_url}\" onload=\"console.log('iframe-loaded')\"></iframe>"
            ),
        )

        with Devtools.connect() as devtools:
            iframe_loaded: Future[None] = Future()

            async def on_console_resource(data):
                for resource in data["array"]:
                    if resource[0] == "console-message":
                        for msg in resource[1]:
                            if "iframe-loaded" in msg.get("arguments", []) and not iframe_loaded.done():
                                iframe_loaded.set_result(None)
                                return

            devtools.client.add_event_listener(
                devtools.targets[0]["actor"],
                Events.Watcher.RESOURCES_AVAILABLE_ARRAY,
                on_console_resource,
            )
            devtools.watcher.watch_resources([Resources.CONSOLE_MESSAGE])
            iframe_loaded.result(5)

            console = WebConsoleActor(devtools.client, devtools.targets[0]["consoleActor"])
            console.evaluate_js_async("document.getElementById('f').remove();")

            report_html = ""
            deadline = time.time() + 5.0
            while time.time() < deadline:
                walker, reports_div = self._navigate_to_about_memory_report(devtools)
                inner_html = walker.inner_html(reports_div["actor"])
                string_actor = StringActor(devtools.client, inner_html["actor"])
                report_html = string_actor.substring(0, inner_html["length"])
                if "-- browsing-context(2)</summary>" not in report_html:
                    break

            assert "-- browsing-context(1)</summary>" in report_html
            assert "-- browsing-context(2)</summary>" not in report_html
            assert f"-- global({iframe_url}, pipeline=" not in report_html

    def test_worker_termination_evicts_worker_actors(self, run_servoshell, web_server_urls):
        run_servoshell(url=f"{web_server_urls[0]}/console/log_object.html")

        with Devtools.connect() as devtools:
            console = WebConsoleActor(devtools.client, devtools.targets[0]["consoleActor"])
            console.evaluate_js_async("window._testWorker = new Worker('/sources/classic_worker.js');")

            found: Future[str] = Future()

            async def on_worker_target(data):
                target = data.get("target", {})
                if "classic_worker.js" in target.get("url", "") and not found.done():
                    found.set_result(target["actor"])

            devtools.client.add_event_listener(
                devtools.watcher.actor_id,
                Events.Watcher.TARGET_AVAILABLE_FORM,
                on_worker_target,
            )

            worker_actor_id = None
            deadline = time.time() + 5.0
            while time.time() < deadline and worker_actor_id is None:
                devtools.watcher.watch_targets(WatcherActor.Targets.WORKER)
                try:
                    worker_actor_id = found.result(0.5)
                except Exception:
                    time.sleep(0.1)

            assert worker_actor_id is not None
            alive_reply = devtools.client.send_receive(
                {"to": worker_actor_id, "type": "getPushSubscription"},
            )
            assert alive_reply.get("error") is None

            console.evaluate_js_async("window._testWorker.terminate();")

            evicted = False
            deadline = time.time() + 5.0
            while time.time() < deadline:
                reply = devtools.client.send_receive(
                    {"to": worker_actor_id, "type": "getPushSubscription"},
                )
                if reply.get("error") == "noSuchActor":
                    evicted = True
                    break
                time.sleep(0.1)

            assert evicted
            # Re-watching workers after termination should succeed without panicking.
            devtools.watcher.watch_targets(WatcherActor.Targets.WORKER)
