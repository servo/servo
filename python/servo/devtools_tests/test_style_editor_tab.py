# Copyright 2013 The Servo Project Developers. See the COPYRIGHT
# file at the top-level directory of this distribution.
#
# Licensed under the Apache License, Version 2.0 <LICENSE-APACHE or
# http://www.apache.org/licenses/LICENSE-2.0> or the MIT license
# <LICENSE-MIT or http://opensource.org/licenses/MIT>, at your
# option. This file may not be copied, modified, or distributed
# except according to those terms.

import os.path
from concurrent.futures import Future

from geckordp.actors.events import Events
from geckordp.actors.resources import Resources

from .utils import Devtools


class TestStyleEditorTab:
    def test_stylesheet_inline(self, run_servoshell, web_server_urls):
        run_servoshell(url=f"{web_server_urls[0]}/stylesheets/inline_style.html")
        with Devtools.connect() as devtools:
            done = Future()
            stylesheets_data = []

            def on_resource(data):
                for [resource_type, resources] in data["array"]:
                    if resource_type == "stylesheet":
                        stylesheets_data.extend(resources)
                        done.set_result(None)

            devtools.client.add_event_listener(
                devtools.targets[0]["actor"],
                Events.Watcher.RESOURCES_AVAILABLE_ARRAY,
                on_resource,
            )
            devtools.watcher.watch_resources([Resources.STYLESHEET])
            done.result(1)

            # Inline sheets won't have href.
            inline_sheet = stylesheets_data[0]
            assert inline_sheet.get("href") is None
            assert inline_sheet["ruleCount"] == 2
            assert not inline_sheet["system"]
            assert not inline_sheet["disabled"]

    def test_stylesheets_available_after_reload(self, run_servoshell, test_dir):
        # a file: page runs in its own script thread and reload closes old pipeline and thread exits.
        run_servoshell(url="file://" + os.path.join(test_dir, "stylesheets/inline_style.html"))
        with Devtools.connect() as devtools:
            target_destroyed = Future()
            target_available = Future()

            def on_target_destroyed(_):
                target_destroyed.set_result(None)

            def on_target_available(data):
                target_available.set_result(data["target"])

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
                    "type": "reloadDescriptor",
                },
            )
            target_destroyed.result(1)
            new_target = target_available.result(1)

            done = Future()
            stylesheets_data = []

            def on_resource(data):
                for [resource_type, resources] in data["array"]:
                    if resource_type == "stylesheet":
                        stylesheets_data.extend(resources)
                        done.set_result(None)

            devtools.client.add_event_listener(
                new_target["actor"],
                Events.Watcher.RESOURCES_AVAILABLE_ARRAY,
                on_resource,
            )

            devtools.watcher.watch_resources([Resources.STYLESHEET])
            done.result(1)

            assert len(stylesheets_data) == 1
            assert stylesheets_data[0]["ruleCount"] == 2

    def test_stylesheet_linked(self, run_servoshell, web_server_urls):
        run_servoshell(url=f"{web_server_urls[0]}/stylesheets/linked_style.html")
        with Devtools.connect() as devtools:
            done = Future()
            stylesheets_data = []

            def on_resource(data):
                for [resource_type, resources] in data["array"]:
                    if resource_type == "stylesheet":
                        stylesheets_data.extend(resources)
                        done.set_result(None)

            devtools.client.add_event_listener(
                devtools.targets[0]["actor"],
                Events.Watcher.RESOURCES_AVAILABLE_ARRAY,
                on_resource,
            )
            devtools.watcher.watch_resources([Resources.STYLESHEET])
            done.result(1)

            # Linked sheets have linked css as href.
            linked_sheet = stylesheets_data[0]
            assert f"{web_server_urls[0]}/stylesheets/styles.css" == linked_sheet["href"]
            assert not linked_sheet["system"]
            assert linked_sheet["ruleCount"] == 1
            assert not linked_sheet["disabled"]

    def test_stylesheet_content(self, run_servoshell, web_server_urls):
        run_servoshell(url=f"{web_server_urls[0]}/stylesheets/linked_style.html")
        with Devtools.connect() as devtools:
            founded_resources = []
            done = Future()

            def on_resource(data):
                for [resource_type, resources] in data["array"]:
                    if resource_type == "stylesheet":
                        founded_resources.extend(resources)
                        done.set_result(None)

            devtools.client.add_event_listener(
                devtools.targets[0]["actor"],
                Events.Watcher.RESOURCES_AVAILABLE_ARRAY,
                on_resource,
            )
            devtools.watcher.watch_resources([Resources.STYLESHEET])
            done.result(1)

            # Test getText by sending the resource id.
            reply = devtools.client.send_receive(
                {
                    "to": devtools.targets[0]["styleSheetsActor"],
                    "type": "getText",
                    "resourceId": founded_resources[0]["resourceId"],
                }
            )
            style_text = reply["text"]["initial"]
            assert "body { background: green; font-size: small; }" in style_text
