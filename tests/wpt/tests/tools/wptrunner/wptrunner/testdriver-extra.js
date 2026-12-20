"use strict";

(function() {
    const pending = new Map();
    const event_target = new EventTarget();

    let result = null;
    let ctx_cmd_id = 0;
    let testharness_context = null;

    window.addEventListener("message", function(event) {
        const data = event.data;

        if (typeof data !== "object" && data !== null) {
            return;
        }

        if (is_test_context() && data.type === "testdriver-command") {
            const command = data.message;
            const ctx_id = command.cmd_id;
            delete command.cmd_id;
            const cmd_id = window.__wptrunner_message_queue.push(command);
            let on_success = (data) => {
                data.type = "testdriver-complete";
                data.cmd_id = ctx_id;
                event.source.postMessage(data, "*");
            };
            let on_failure = (data) => {
                data.type = "testdriver-complete";
                data.cmd_id = ctx_id;
                event.source.postMessage(data, "*");
            };
            pending.set(cmd_id, [on_success, on_failure]);
        } else if (data.type === "testdriver-complete") {
            const cmd_id = data.cmd_id;
            const [on_success, on_failure] = pending.get(cmd_id);
            pending.delete(cmd_id);
            const resolver = data.status === "success" ? on_success : on_failure;
            resolver(data);
            if (is_test_context()) {
                window.__wptrunner_process_next_event();
            }
        } else if (data.type === "testdriver-event") {
            const event_data = JSON.parse(data.message);
            const event_name = event_data.method;
            const testdriver_event = new Event(event_name);
            testdriver_event.payload = event_data.params;
            event_target.dispatchEvent(testdriver_event);
        } else {
            return;
        }

        // Don't expose testdriver.js-internal messages to tests. Because
        // `testdriver.js` precedes test scripts in the markup, this "message"
        // listener should be registered and run first [0].
        //
        // [0]: https://html.spec.whatwg.org/multipage/webappapis.html#event-handler-attributes
        event.stopImmediatePropagation();
    });

    const root_classes = document.documentElement.classList;
    // For non-testharness tests, the presence of `(ref)test-wait` indicates
    // it's the "main" browsing context through which testdriver actions are
    // routed. Evaluate this eagerly before the test starts and removes these
    // classes.
    if (root_classes.contains("reftest-wait") || root_classes.contains("test-wait")) {
      window.__wptrunner_is_test_context = true;
    }

    function is_test_context() {
      return !!window.__wptrunner_is_test_context;
    }

    // Code copied from /common/utils.js
    function rand_int(bits) {
        if (bits < 1 || bits > 53) {
            throw new TypeError();
        } else {
            if (bits >= 1 && bits <= 30) {
                return 0 | ((1 << bits) * Math.random());
             } else {
                var high = (0 | ((1 << (bits - 30)) * Math.random())) * (1 << 30);
                var low = 0 | ((1 << 30) * Math.random());
                return  high + low;
            }
        }
    }

    function to_hex(x, length) {
        var rv = x.toString(16);
        while (rv.length < length) {
            rv = "0" + rv;
        }
        return rv;
    }

    function get_window_id(win) {
        if (win == window && is_test_context()) {
            return null;
        }
        if (!win.__wptrunner_id) {
            // generate a uuid
            win.__wptrunner_id = [to_hex(rand_int(32), 8),
                                  to_hex(rand_int(16), 4),
                                  to_hex(0x4000 | rand_int(12), 4),
                                  to_hex(0x8000 | rand_int(14), 4),
                                  to_hex(rand_int(48), 12)].join("-");
        }
        return win.__wptrunner_id;
    }

    const get_context = function(element) {
        if (!element) {
            return null;
        }
        let elementWindow = element.ownerDocument.defaultView;
        if (!elementWindow) {
            throw new Error("Browsing context for element was detached");
        }
        return elementWindow;
    };

    const get_selector = function(element) {
        let selector;

        if (element.id) {
            const id = element.id;

            selector = "#";
            // escape everything, because it's easy to implement
            for (let i = 0, len = id.length; i < len; i++) {
                selector += '\\' + id.charCodeAt(i).toString(16) + ' ';
            }
        } else {
            // push and then reverse to avoid O(n) unshift in the loop
            let segments = [];
            let el = element;
            while (el && el.parentElement) {
                let segment = "*|" + el.localName;
                let nth = Array.prototype.indexOf.call(el.parentNode.children, el) + 1;
                segments.push(segment + ":nth-child(" + nth + ")");
                el = el.parentElement;
            }
            if (element.getRootNode() == element.ownerDocument) {
              segments.push(":root");
            } else {
              segments.push(":scope");
            }
            segments.reverse();

            selector = segments.join(" > ");
        }

        return selector;
    };

    const get_selector_array = function(element) {
        let selectors = [];
        let current = element;

        do {
            selectors.push(get_selector(current));
            current = current.getRootNode().host;
        } while (current);

        return selectors.reverse();
    };

    /**
     * Create an action and return a promise that resolves when the action is complete.
     * @param name: The name of the action to create.
     * @param params: The properties to pass to the action.
     * @return {Promise<any>}: A promise that resolves with the action result when the action is complete.
     */
    const create_action = function(name, params) {
        let cmd_id;
        const action_msg = {type: "action",
                            action: name,
                            params};
        if (is_test_context()) {
            cmd_id = window.__wptrunner_message_queue.push(action_msg);
        } else {
            if (testharness_context === null) {
                throw new Error("Tried to run in a non-testharness window without a call to set_test_context");
            }
            cmd_id = ctx_cmd_id++;
            action_msg.cmd_id = cmd_id;
            window.test_driver.message_test({type: "testdriver-command",
                                             message: action_msg});
        }
        const pending_promise = new Promise(function(resolve, reject) {
            const on_success = data => {
                result = JSON.parse(data.message).result;
                resolve(result);
            };
            const on_failure = data => {
                reject(`${data.status}: ${data.message}`);
            };
            pending.set(cmd_id, [on_success, on_failure]);
        });
        return pending_promise;
    };

    /**
     * Create an action in a specific context and return a promise that
     * resolves when the action is complete. This is required for WebDriver
     * Classic actions, as they require a specific context.
     * @param name: The name of the action to create.
     * @param context: The context in which to run the action: a `WindowProxy`,
     * a WebDriver window handle, or `null` for the current window.
     * @param params: The properties to pass to the action.
     * @return {Promise<any>}: A promise that resolves with the action result
     * when the action is complete.
     */
    const create_context_action = function (name, context, params) {
        const context_params = {...params};
        if (context) {
            // A string context is already a WebDriver window handle,
            // only WindowProxy needs converting to an id.
            context_params.context = typeof context === "string" ?
                context : get_window_id(context);
        }
        if (context === null && !is_test_context()) {
            context_params.context = get_window_id(window);
        }
        return create_action(name, context_params);
    };

    /**
     * @returns {Promise<(function(): Promise<void>)>}: callback for
     * unsubscribing from the created subscription.
     */
    const subscribe = async function (params) {
        const action_result = await create_action("bidi.session.subscribe", {
            // Default to subscribing to the window's events.
            contexts: [window],
            ...params
        });
        const subscription_id = action_result["subscription"];

        return async ()=>{
            await create_action("bidi.session.unsubscribe", {
                // Default to subscribing to the window's events.
                subscriptions: [subscription_id]
            });
        }
    };
    window.test_driver_internal.in_automation = true;

    window.test_driver_internal.bidi.bluetooth.handle_request_device_prompt =
        function(params) {
        return create_action('bidi.bluetooth.handle_request_device_prompt', {
            // Default to the current window.
            context: window,
            ...params
        });
    }

    window.test_driver_internal.bidi.bluetooth.simulate_adapter =
        function(params) {
        return create_action("bidi.bluetooth.simulate_adapter", {
            // Default to the current window.
            context: window,
            ...params
        });
    }

    window.test_driver_internal.bidi.bluetooth.disable_simulation =
        function(params) {
        return create_action('bidi.bluetooth.disable_simulation', {
            // Default to the current window.
            context: window,
            ...params
        });
    }

    window.test_driver_internal.bidi.bluetooth.simulate_preconnected_peripheral =
        function(params) {
        return create_action('bidi.bluetooth.simulate_preconnected_peripheral', {
            // Default to the current window.
            context: window,
            ...params
        });
    }

    window.test_driver_internal.bidi.bluetooth.simulate_gatt_connection_response =
        function(params) {
        return create_action('bidi.bluetooth.simulate_gatt_connection_response', {
            // Default to the current window.
            context: window,
            ...params
        });
    }

    window.test_driver_internal.bidi.bluetooth.simulate_gatt_disconnection =
        function(params) {
        return create_action('bidi.bluetooth.simulate_gatt_disconnection', {
            // Default to the current window.
            context: window,
            ...params
        });
    }

    window.test_driver_internal.bidi.bluetooth.simulate_gatt_mtu_change =
        function(params) {
        return create_action('bidi.bluetooth.simulate_gatt_mtu_change', {
            // Default to the current window.
            context: window,
            ...params
        });
    }

    window.test_driver_internal.bidi.bluetooth.simulate_service =
        function(params) {
        return create_action('bidi.bluetooth.simulate_service', {
            // Default to the current window.
            context: window,
            ...params
        });
    }

    window.test_driver_internal.bidi.bluetooth.simulate_characteristic =
        function(params) {
        return create_action('bidi.bluetooth.simulate_characteristic', {
            // Default to the current window.
            context: window,
            ...params
        });
    }

    window.test_driver_internal.bidi.bluetooth.simulate_characteristic_response =
        function(params) {
        return create_action('bidi.bluetooth.simulate_characteristic_response', {
            // Default to the current window.
            context: window,
            ...params
        });
    }

    window.test_driver_internal.bidi.bluetooth.simulate_descriptor =
        function(params) {
        return create_action('bidi.bluetooth.simulate_descriptor', {
            // Default to the current window.
            context: window,
            ...params
        });
    }

    window.test_driver_internal.bidi.bluetooth.simulate_descriptor_response =
        function(params) {
        return create_action('bidi.bluetooth.simulate_descriptor_response', {
            // Default to the current window.
            context: window,
            ...params
        });
    }

    window.test_driver_internal.bidi.bluetooth.request_device_prompt_updated.subscribe =
        function(params) {
        return subscribe(
            {...params, events: ['bluetooth.requestDevicePromptUpdated']})
    };

    window.test_driver_internal.bidi.bluetooth.request_device_prompt_updated.on =
        function(callback) {
        const on_event = (event) => {
            callback(event.payload);
        };
        event_target.addEventListener(
            'bluetooth.requestDevicePromptUpdated', on_event);
        return () => event_target.removeEventListener(
                    'bluetooth.requestDevicePromptUpdated', on_event);
    };

    window.test_driver_internal.bidi.bluetooth.gatt_connection_attempted.subscribe =
        function(params) {
        return subscribe(
            {...params, events: ['bluetooth.gattConnectionAttempted']})
    };

    window.test_driver_internal.bidi.bluetooth.gatt_connection_attempted.on =
        function(callback) {
        const on_event = (event) => {
            callback(event.payload);
        };
        event_target.addEventListener(
            'bluetooth.gattConnectionAttempted', on_event);
        return () => event_target.removeEventListener(
                    'bluetooth.gattConnectionAttempted', on_event);
    };

    window.test_driver_internal.bidi.bluetooth.characteristic_event_generated.subscribe =
        function(params) {
        return subscribe(
            {...params, events: ['bluetooth.characteristicEventGenerated']})
    };

    window.test_driver_internal.bidi.bluetooth.characteristic_event_generated.on =
        function(callback) {
        const on_event = (event) => {
            callback(event.payload);
        };
        event_target.addEventListener(
            'bluetooth.characteristicEventGenerated', on_event);
        return () => event_target.removeEventListener(
                    'bluetooth.characteristicEventGenerated', on_event);
    };

    window.test_driver_internal.bidi.bluetooth.descriptor_event_generated.subscribe =
        function(params) {
        return subscribe(
            {...params, events: ['bluetooth.descriptorEventGenerated']});
    };

    window.test_driver_internal.bidi.bluetooth.descriptor_event_generated.on =
        function(callback) {
        const on_event = (event) => {
            callback(event.payload);
        };
        event_target.addEventListener(
            'bluetooth.descriptorEventGenerated', on_event);
        return () => event_target.removeEventListener(
                    'bluetooth.descriptorEventGenerated', on_event);
    };

    window.test_driver_internal.bidi.browser.set_file_dialog_behavior =
        function (params) {
            return create_action(
                "bidi.browser.set_file_dialog_behavior",
                params ?? {});
        };

    window.test_driver_internal.bidi.browsing_context = {
        set_viewport: function(params) {
            const actionParams = {...(params ?? {})};
            const hasContext = "context" in actionParams &&
                actionParams.context !== undefined;
            const hasUserContexts = "userContexts" in actionParams &&
                actionParams.userContexts !== undefined;

            if (hasContext && hasUserContexts) {
                throw new Error(
                    "`context` and `userContexts` are mutually exclusive in set_viewport");
            }
            if (!hasContext && !hasUserContexts) {
                // browsingContext.setViewport requires exactly one of `context`
                // or `userContexts`. Default to the current window if neither was provided.
                actionParams.context = window;
            }
            return create_action("bidi.browsing_context.set_viewport", actionParams);
        }
    };

    window.test_driver_internal.bidi.emulation.set_geolocation_override =
        function (params) {
            if ('coordinates' in params && 'error' in params) {
                throw new Error(
                    "`coordinates` and `error` are mutually exclusive in set_geolocation_override");
            }

            return create_action("bidi.emulation.set_geolocation_override", {
                // Default to the current window.
                contexts: [window],
                ...(params ?? {})
            });
        }

    window.test_driver_internal.bidi.user_agent_client_hints = { 
        set_client_hints_override: function(params) { 
            return create_action("bidi.user_agent_client_hints.set_client_hints_override", { 
                contexts: [window], 
                ...(params ?? {}) 
            }); 
        } 
    };

    window.test_driver_internal.bidi.emulation.set_locale_override = function (params) {
        return create_action("bidi.emulation.set_locale_override", {
            // Default to the current window.
            contexts: [window],
            ...(params ?? {})
        });
    };

    window.test_driver_internal.bidi.emulation.set_media_features_override =
        function (params) {
            return create_action(
                "bidi.emulation.set_media_features_override", {
                    // Default to the current window.
                    contexts: [window],
                    ...(params ?? {})
                });
        }

    window.test_driver_internal.bidi.emulation.set_screen_orientation_override =
        function (params) {
            return create_action(
                "bidi.emulation.set_screen_orientation_override", {
                    // Default to the current window.
                    contexts: [window],
                    ...(params ?? {})
                });
        }

    window.test_driver_internal.bidi.emulation.set_scrollbar_type_override =
        function (params) {
            return create_action(
                "bidi.emulation.set_scrollbar_type_override", {
                    // Default to the current window.
                    contexts: [window],
                    ...(params ?? {})
                });
        }

    window.test_driver_internal.bidi.emulation.set_text_layout_mode_override =
        function (params) {
            return create_action(
                "bidi.emulation.set_text_layout_mode_override", {
                    // Default to the current window.
                    contexts: [window],
                    ...(params ?? {})
                });
        }

    window.test_driver_internal.bidi.emulation.set_touch_override =
        function (params) {
            return create_action(
                "bidi.emulation.set_touch_override", {
                    // Default to the current window.
                    contexts: [window],
                    ...(params ?? {})
                });
        }

    window.test_driver_internal.bidi.emulation.set_viewport_meta_override =
        function (params) {
            return create_action(
                "bidi.emulation.set_viewport_meta_override", {
                    // Default to the current window.
                    contexts: [window],
                    ...(params ?? {})
                });
        }

    window.test_driver_internal.bidi.log.entry_added.subscribe =
        function (params) {
            return subscribe({
                ...params,
                events: ["log.entryAdded"]
            })
        };

    window.test_driver_internal.bidi.log.entry_added.on = function (callback) {
        const on_event = (event) => {
            callback(event.payload);
        };
        event_target.addEventListener("log.entryAdded", on_event);
        return () => event_target.removeEventListener("log.entryAdded",
            on_event);
    };

    window.test_driver_internal.bidi.permissions.set_permission = function (params) {
        return create_action("bidi.permissions.set_permission", {
            // Default to the current window's origin.
            origin: window.location.origin,
            ...params
        });
    };

    window.test_driver_internal.set_test_context = function(context) {
        if (is_test_context()) {
            throw new Error("Tried to set testharness context in a window containing testharness.js");
        }
        testharness_context = context;
    };

    window.test_driver_internal.click = function(element) {
        const selectors = get_selector_array(element);
        const context = get_context(element);
        return create_context_action("click", context, {selectors});
    };

    window.test_driver_internal.delete_all_cookies = function(context=null) {
        return create_context_action("delete_all_cookies", context, {});
    };

    window.test_driver_internal.get_all_cookies = function(context=null) {
        return create_context_action("get_all_cookies", context, {});
    };

    window.test_driver_internal.install_web_extension = function (params, context=null) {
        return create_context_action("install_web_extension", context, {...params});
    }

    window.test_driver_internal.uninstall_web_extension = function (extension_id, context=null) {
        return create_context_action("uninstall_web_extension", context, {extension_id});
    }

    window.test_driver_internal.get_computed_label = function(element) {
        const selectors = get_selector_array(element);
        const context = get_context(element);
        return create_context_action("get_computed_label", context, {selectors});
    };

    window.test_driver_internal.get_computed_role = function(element) {
        const selectors = get_selector_array(element);
        const context = get_context(element);
        return create_context_action("get_computed_role", context, {selectors});
    };

    window.test_driver_internal.get_accessibility_properties_for_element = function(element) {
        const selector = get_selector(element);
        const context = get_context(element);
        return create_context_action("get_accessibility_properties_for_element", context, {selector});
    };

    window.test_driver_internal.get_accessibility_properties_for_accessibility_node = function(accId, context=null) {
        return create_context_action("get_accessibility_properties_for_accessibility_node", context, { accId });
    };

    window.test_driver_internal.get_named_cookie = function(name, context=null) {
        return create_context_action("get_named_cookie", context, {name});
    };

    window.test_driver_internal.create_window = function(type=null, context=null) {
        return create_context_action("create_window", context, {type});
    };

    window.test_driver_internal.navigate = function(url, context=null) {
        return create_context_action("navigate", context, {url});
    };

    window.test_driver_internal.refresh = function(context=null) {
        return create_context_action("refresh", context, {});
    };

    window.test_driver_internal.minimize_window = function(context=null) {
        return create_context_action("minimize_window", context, {});
    };

    window.test_driver_internal.set_window_rect = function(rect, context=null) {
        return create_context_action("set_window_rect", context, {rect});
    };

    window.test_driver_internal.get_window_rect = function(context=null) {
        return create_context_action("get_window_rect", context, {});
    };

    window.test_driver_internal.send_keys = function(element, keys) {
        const selectors = get_selector_array(element);
        const context = get_context(element);
        return create_context_action("send_keys", context, {selectors, keys});
    };

    window.test_driver_internal.action_sequence = function(actions, context=null) {
        for (let actionSequence of actions) {
            if (actionSequence.type == "pointer") {
                for (let action of actionSequence.actions) {
                    // The origin of each action can only be an element or a string of a value "viewport" or "pointer".
                    if (action.type == "pointerMove" && typeof(action.origin) != 'string') {
                        let action_context = get_context(action.origin);
                        action.origin = {selectors: get_selector_array(action.origin)};
                        if (context !== null && action_context !== context) {
                            throw new Error("Actions must be in a single context");
                        }
                        context = action_context;
                    }
                }
            }
        }
        return create_context_action("action_sequence", context, {actions});
    };

    window.test_driver_internal.generate_test_report = function(message, context=null) {
        return create_context_action("generate_test_report", context, {message});
    };

    window.test_driver_internal.set_permission = function(permission_params, context=null) {
        return create_context_action("set_permission", context, {permission_params});
    };

    window.test_driver_internal.add_virtual_authenticator = function(config, context=null) {
        return create_context_action("add_virtual_authenticator", context, {config});
    };

    window.test_driver_internal.remove_virtual_authenticator = function(authenticator_id, context=null) {
        return create_context_action("remove_virtual_authenticator", context, {authenticator_id});
    };

    window.test_driver_internal.add_credential = function(authenticator_id, credential, context=null) {
        return create_context_action("add_credential", context, {authenticator_id, credential});
    };

    window.test_driver_internal.get_credentials = function(authenticator_id, context=null) {
        return create_context_action("get_credentials", context, {authenticator_id});
    };

    window.test_driver_internal.remove_credential = function(authenticator_id, credential_id, context=null) {
        return create_context_action("remove_credential", context, {authenticator_id, credential_id});
    };

    window.test_driver_internal.remove_all_credentials = function(authenticator_id, context=null) {
        return create_context_action("remove_all_credentials", context, {authenticator_id});
    };

    window.test_driver_internal.set_user_verified = function(authenticator_id, uv, context=null) {
        return create_context_action("set_user_verified", context, {authenticator_id, uv});
    };

    window.test_driver_internal.set_credential_properties = function(authenticator_id, credential_id, props, context=null) {
        return create_context_action("set_credential_properties", context, {authenticator_id, credential_id, props});
    };

    window.test_driver_internal.set_spc_transaction_mode = function(mode, context = null) {
        return create_context_action("set_spc_transaction_mode", context, {mode});
    };

    window.test_driver_internal.set_rph_registration_mode = function(mode, context = null) {
        return create_context_action("set_rph_registration_mode", context, {mode});
    };

    window.test_driver_internal.cancel_fedcm_dialog = function(context = null) {
        return create_context_action("cancel_fedcm_dialog", context, {});
    };

    window.test_driver_internal.click_fedcm_dialog_button = function(dialog_button, context = null) {
        return create_context_action("click_fedcm_dialog_button", context, {dialog_button});
    };

    window.test_driver_internal.select_fedcm_account = function(account_index, context = null) {
        return create_context_action("select_fedcm_account", context, {account_index});
    };

    window.test_driver_internal.get_fedcm_account_list = function(context = null) {
        return create_context_action("get_fedcm_account_list", context, {});
    };

    window.test_driver_internal.get_fedcm_dialog_title = function(context = null) {
        return create_context_action("get_fedcm_dialog_title", context, {});
    };

    window.test_driver_internal.get_fedcm_dialog_type = function(context = null) {
        return create_context_action("get_fedcm_dialog_type", context, {});
    };

    window.test_driver_internal.set_fedcm_delay_enabled = function(enabled, context = null) {
        return create_context_action("set_fedcm_delay_enabled", context, {enabled});
    };

    window.test_driver_internal.reset_fedcm_cooldown = function(context = null) {
        return create_context_action("reset_fedcm_cooldown", context, {});
    };

    window.test_driver_internal.set_virtual_wallet_behavior = function(action, protocol=null, response=null, context=null) {
        return create_action("set_virtual_wallet_behavior", {
            // Default to the current window.
            context: context ?? window,
            action, protocol, response});
    };

    window.test_driver_internal.create_virtual_sensor = function(sensor_type, sensor_params={}, context=null) {
        return create_context_action("create_virtual_sensor", context, {sensor_type, sensor_params});
    };

    window.test_driver_internal.update_virtual_sensor = function(sensor_type, reading, context=null) {
        return create_context_action("update_virtual_sensor", context, {sensor_type, reading});
    };

    window.test_driver_internal.remove_virtual_sensor = function(sensor_type, context=null) {
        return create_context_action("remove_virtual_sensor", context, {sensor_type});
    };

    window.test_driver_internal.get_virtual_sensor_information = function(sensor_type, context=null) {
        return create_context_action("get_virtual_sensor_information", context, {sensor_type});
    };

    window.test_driver_internal.set_device_posture = function(posture, context=null) {
        return create_context_action("set_device_posture", context, {posture});
    };

    window.test_driver_internal.clear_device_posture = function(context=null) {
        return create_context_action("clear_device_posture", context, {});
    };

    window.test_driver_internal.run_bounce_tracking_mitigations = function (context = null) {
        return create_context_action("run_bounce_tracking_mitigations", context, {});
    };

    window.test_driver_internal.create_virtual_pressure_source = function(source_type, metadata={}, context=null) {
        return create_context_action("create_virtual_pressure_source", context, {source_type, metadata});
    };

    window.test_driver_internal.update_virtual_pressure_source = function(source_type, sample, own_contribution_estimate, context=null) {
        return create_context_action("update_virtual_pressure_source", context, {source_type, sample, own_contribution_estimate});
    };

    window.test_driver_internal.remove_virtual_pressure_source = function(source_type, context=null) {
        return create_context_action("remove_virtual_pressure_source", context, {source_type});
    };

    window.test_driver_internal.set_protected_audience_k_anonymity = function(
        owner, name, hashes, context=null) {
      return create_context_action(
          'set_protected_audience_k_anonymity', context, {owner, name, hashes});
    };

    window.test_driver_internal.set_display_features = function(features, context=null) {
        return create_context_action("set_display_features", context, {features});
    };

    window.test_driver_internal.clear_display_features = function(context=null) {
        return create_context_action("clear_display_features", context, {});
    }

    window.test_driver_internal.get_global_privacy_control = function(context=null) {
        return create_action("get_global_privacy_control", {});
    };

    window.test_driver_internal.set_global_privacy_control = function(gpc, context=null) {
        return create_action("set_global_privacy_control", {gpc});
    };
  
  
    window.test_driver_internal.bidi.speculation.prefetch_status_updated.subscribe =
        function(params) {
        return subscribe(
            {...params, events: ['speculation.prefetchStatusUpdated']})
    };

    window.test_driver_internal.bidi.speculation.prefetch_status_updated.on =
        function(callback) {
        const on_event = (event) => {
            callback(event.payload);
        };
        event_target.addEventListener(
            'speculation.prefetchStatusUpdated', on_event);
        return () => event_target.removeEventListener(
                    'speculation.prefetchStatusUpdated', on_event);
    }; 
})();
