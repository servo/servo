# mypy: allow-untyped-defs

from typing import Any, Mapping
webdriver = None


def do_delayed_imports():
    global webdriver
    import webdriver


def get_browsing_context_id(context):
    """
    :param context: Either a string representing the browsing context id, or a
    BiDi serialized window proxy object. In the latter case, the value is
    extracted from the serialized object.
    :return: The browsing context id.
    """
    if isinstance(context, str):
        return context
    elif isinstance(context, webdriver.bidi.protocol.BidiWindow):
        # Context can be a serialized WindowProxy.
        return context.browsing_context
    raise ValueError("Unexpected context type: %s" % context)

class BidiBluetoothAction:
    def __init__(self, logger, protocol):
        do_delayed_imports()
        self.logger = logger
        self.protocol = protocol

    async def __call__(self, payload):
        if "context" not in payload:
            raise ValueError("Missing required parameter: context")

        context = get_browsing_context_id(payload["context"])
        if isinstance(context, str):
            pass
        elif isinstance(context, webdriver.bidi.protocol.BidiWindow):
            # Context can be a serialized WindowProxy.
            context = context.browsing_context
        else:
            raise ValueError("Unexpected context type: %s" % context)
        return await self.execute(context, payload)

    async def execute(self, context: str, payload: Mapping[str, Any]) -> Any:
        raise NotImplementedError

class BidiBluetoothHandleRequestDevicePrompt(BidiBluetoothAction):
    name = "bidi.bluetooth.handle_request_device_prompt"

    def __init__(self, logger, protocol):
        do_delayed_imports()
        self.logger = logger
        self.protocol = protocol

    async def execute(self, context: str, payload: Mapping[str, Any]) -> Any:
        prompt = payload["prompt"]
        accept = payload["accept"]
        device = payload["device"]
        return await self.protocol.bidi_bluetooth.handle_request_device_prompt(context, prompt, accept, device)

class BidiBluetoothSimulateAdapterAction(BidiBluetoothAction):
    name = "bidi.bluetooth.simulate_adapter"

    async def execute(self, context: str, payload: Mapping[str, Any]) -> Any:
        state = payload["state"]
        return await self.protocol.bidi_bluetooth.simulate_adapter(context,
                                                                   state)

class BidiBluetoothDisableSimulationAction(BidiBluetoothAction):
    name = "bidi.bluetooth.disable_simulation"

    async def execute(self, context: str, payload: Mapping[str, Any]) -> Any:
        return await self.protocol.bidi_bluetooth.disable_simulation(context)

class BidiBluetoothSimulatePreconnectedPeripheralAction(BidiBluetoothAction):
    name = "bidi.bluetooth.simulate_preconnected_peripheral"

    async def execute(self, context: str, payload: Mapping[str, Any]) -> Any:
        address = payload["address"]
        name = payload["name"]
        manufacturer_data = payload["manufacturerData"]
        known_service_uuids = payload["knownServiceUuids"]
        return await self.protocol.bidi_bluetooth.simulate_preconnected_peripheral(
            context, address, name, manufacturer_data, known_service_uuids)

class BidiBluetoothSimulateGattConnectionResponseAction(BidiBluetoothAction):
    name = "bidi.bluetooth.simulate_gatt_connection_response"

    async def execute(self, context: str, payload: Mapping[str, Any]) -> Any:
        address = payload["address"]
        code = payload["code"]
        return await self.protocol.bidi_bluetooth.simulate_gatt_connection_response(
            context, address, code)

class BidiBluetoothSimulateGattDisconnectionAction(BidiBluetoothAction):
    name = "bidi.bluetooth.simulate_gatt_disconnection"

    async def execute(self, context: str, payload: Mapping[str, Any]) -> Any:
        address = payload["address"]
        return await self.protocol.bidi_bluetooth.simulate_gatt_disconnection(
            context, address)

class BidiBluetoothSimulateGattMtuChangeAction(BidiBluetoothAction):
    name = "bidi.bluetooth.simulate_gatt_mtu_change"

    async def execute(self, context: str, payload: Mapping[str, Any]) -> Any:
        address = payload["address"]
        mtu = payload["mtu"]
        return await self.protocol.bidi_bluetooth.simulate_gatt_mtu_change(
            context, address, mtu)

class BidiBluetoothSimulateServiceAction(BidiBluetoothAction):
    name = "bidi.bluetooth.simulate_service"

    async def execute(self, context: str, payload: Mapping[str, Any]) -> Any:
        address = payload["address"]
        uuid = payload["uuid"]
        type = payload["type"]
        return await self.protocol.bidi_bluetooth.simulate_service(
            context, address, uuid, type)

class BidiBluetoothSimulateCharacteristicAction(BidiBluetoothAction):
    name = "bidi.bluetooth.simulate_characteristic"

    async def execute(self, context: str, payload: Mapping[str, Any]) -> Any:
        address = payload["address"]
        service_uuid = payload["serviceUuid"]
        characteristic_uuid = payload["characteristicUuid"]
        characteristic_properties = payload["characteristicProperties"]
        type = payload["type"]
        return await self.protocol.bidi_bluetooth.simulate_characteristic(
            context, address, service_uuid, characteristic_uuid, characteristic_properties, type)

class BidiBluetoothSimulateCharacteristicResponseAction(BidiBluetoothAction):
    name = "bidi.bluetooth.simulate_characteristic_response"

    async def execute(self, context: str, payload: Mapping[str, Any]) -> Any:
        address = payload["address"]
        service_uuid = payload["serviceUuid"]
        characteristic_uuid = payload["characteristicUuid"]
        type = payload["type"]
        code = payload["code"]
        data = payload["data"]
        return await self.protocol.bidi_bluetooth.simulate_characteristic_response(
            context, address, service_uuid, characteristic_uuid, type, code, data)

class BidiBluetoothSimulateDescriptorAction(BidiBluetoothAction):
    name = "bidi.bluetooth.simulate_descriptor"

    async def execute(self, context: str, payload: Mapping[str, Any]) -> Any:
        address = payload["address"]
        service_uuid = payload["serviceUuid"]
        characteristic_uuid = payload["characteristicUuid"]
        descriptor_uuid = payload["descriptorUuid"]
        type = payload["type"]
        return await self.protocol.bidi_bluetooth.simulate_descriptor(
            context, address, service_uuid, characteristic_uuid, descriptor_uuid, type)

class BidiBluetoothSimulateDescriptorResponseAction(BidiBluetoothAction):
    name = "bidi.bluetooth.simulate_descriptor_response"

    async def execute(self, context: str, payload: Mapping[str, Any]) -> Any:
        address = payload["address"]
        service_uuid = payload["serviceUuid"]
        characteristic_uuid = payload["characteristicUuid"]
        descriptor_uuid = payload["descriptorUuid"]
        type = payload["type"]
        code = payload["code"]
        data = payload["data"]
        return await self.protocol.bidi_bluetooth.simulate_descriptor_response(
            context, address, service_uuid, characteristic_uuid, descriptor_uuid, type, code, data)

class BidiBrowsingContextSetViewportAction:
    name = "bidi.browsing_context.set_viewport"

    def __init__(self, logger, protocol):
        do_delayed_imports()
        self.logger = logger
        self.protocol = protocol

    async def __call__(self, payload):
        if "context" in payload and "userContexts" in payload:
            raise ValueError("`context` and `userContexts` are mutually exclusive")

        if "context" in payload:
            if payload["context"] is None:
                raise ValueError("`context` must not be null")
            context = get_browsing_context_id(payload["context"])
        else:
            context = None

        viewport = (
            payload["viewport"]
            if "viewport" in payload
            else webdriver.bidi.undefined.UNDEFINED
        )
        device_pixel_ratio = (
            payload["devicePixelRatio"]
            if "devicePixelRatio" in payload
            else webdriver.bidi.undefined.UNDEFINED
        )

        if "userContexts" in payload:
            user_contexts = payload["userContexts"]
            if user_contexts is None:
                raise ValueError("`userContexts` must not be null")
            if len(user_contexts) == 0:
                raise ValueError("At least one user context must be provided")
        else:
            user_contexts = None

        if context is None and user_contexts is None:
            raise ValueError("Either `context` or `userContexts` must be provided")

        return await self.protocol.bidi_browsing_context.set_viewport(
            context=context,
            viewport=viewport,
            device_pixel_ratio=device_pixel_ratio,
            user_contexts=user_contexts)

class BidiEmulationSetGeolocationOverrideAction:
    name = "bidi.emulation.set_geolocation_override"

    def __init__(self, logger, protocol):
        do_delayed_imports()
        self.logger = logger
        self.protocol = protocol

    async def __call__(self, payload):
        if "error" in payload and "coordinates" in payload:
            raise ValueError(
                "Params `error` and `coordinates` are mutually exclusive")

        # If `error` is present, set it. Otherwise, use `UNDEFINED`.
        error = payload['error'] if 'error' in payload else webdriver.bidi.undefined.UNDEFINED
        coordinates = webdriver.bidi.undefined.UNDEFINED
        if 'coordinates' in payload:
            coordinates = payload['coordinates']
        elif error is webdriver.bidi.undefined.UNDEFINED:
            # If `error` is not present, pass `coordinates` of null.
            coordinates = None

        if "contexts" not in payload:
            raise ValueError("Missing required parameter: contexts")
        contexts = []
        for context in payload["contexts"]:
            contexts.append(get_browsing_context_id(context))
        if len(contexts) == 0:
            raise ValueError("At least one context must be provided")

        return await self.protocol.bidi_emulation.set_geolocation_override(
            coordinates, error, contexts)


class BidiEmulationSetLocaleOverrideAction:
    name = "bidi.emulation.set_locale_override"

    def __init__(self, logger, protocol):
        do_delayed_imports()
        self.logger = logger
        self.protocol = protocol

    async def __call__(self, payload):
        locale = payload['locale'] if 'locale' in payload else None

        if "contexts" not in payload:
            raise ValueError("Missing required parameter: contexts")
        contexts = []
        for context in payload["contexts"]:
            contexts.append(get_browsing_context_id(context))
        if len(contexts) == 0:
            raise ValueError("At least one context must be provided")

        return await self.protocol.bidi_emulation.set_locale_override(locale,
                                                                      contexts)


class BidiEmulationSetMediaFeaturesOverrideAction:
    name = "bidi.emulation.set_media_features_override"

    def __init__(self, logger, protocol):
        do_delayed_imports()
        self.logger = logger
        self.protocol = protocol

    async def __call__(self, payload):
        features = payload['features'] \
            if 'features' in payload \
            else None

        if "contexts" not in payload:
            raise ValueError("Missing required parameter: contexts")
        contexts = []
        for context in payload["contexts"]:
            contexts.append(get_browsing_context_id(context))
        if len(contexts) == 0:
            raise ValueError("At least one context must be provided")

        return await self.protocol.bidi_emulation.set_media_features_override(
            features, contexts)


class BidiEmulationSetScreenOrientationOverrideAction:
    name = "bidi.emulation.set_screen_orientation_override"

    def __init__(self, logger, protocol):
        do_delayed_imports()
        self.logger = logger
        self.protocol = protocol

    async def __call__(self, payload):
        screen_orientation = payload['screenOrientation'] \
            if 'screenOrientation' in payload \
            else None

        if "contexts" not in payload:
            raise ValueError("Missing required parameter: contexts")
        contexts = []
        for context in payload["contexts"]:
            contexts.append(get_browsing_context_id(context))
        if len(contexts) == 0:
            raise ValueError("At least one context must be provided")

        return await self.protocol.bidi_emulation.set_screen_orientation_override(
            screen_orientation, contexts)


class BidiEmulationSetScrollbarTypeOverrideAction:
    name = "bidi.emulation.set_scrollbar_type_override"

    def __init__(self, logger, protocol):
        do_delayed_imports()
        self.logger = logger
        self.protocol = protocol

    async def __call__(self, payload):
        scrollbar_type = payload['scrollbarType'] \
            if 'scrollbarType' in payload \
            else None

        if "contexts" not in payload:
            raise ValueError("Missing required parameter: contexts")
        contexts = []
        for context in payload["contexts"]:
            contexts.append(get_browsing_context_id(context))
        if len(contexts) == 0:
            raise ValueError("At least one context must be provided")

        return await self.protocol.bidi_emulation.set_scrollbar_type_override(
            scrollbar_type, contexts)


class BidiEmulationSetTextLayoutModeOverrideAction:
    name = "bidi.emulation.set_text_layout_mode_override"

    def __init__(self, logger, protocol):
        do_delayed_imports()
        self.logger = logger
        self.protocol = protocol

    async def __call__(self, payload):
        text_layout_mode = payload['textLayoutMode'] \
            if 'textLayoutMode' in payload \
            else None

        if "contexts" not in payload:
            raise ValueError("Missing required parameter: contexts")
        contexts = []
        for context in payload["contexts"]:
            contexts.append(get_browsing_context_id(context))
        if len(contexts) == 0:
            raise ValueError("At least one context must be provided")

        return await self.protocol.bidi_emulation.set_text_layout_mode_override(
            text_layout_mode, contexts)


class BidiEmulationSetTouchOverrideAction:
    name = "bidi.emulation.set_touch_override"

    def __init__(self, logger, protocol):
        do_delayed_imports()
        self.logger = logger
        self.protocol = protocol

    async def __call__(self, payload):
        max_touch_points = payload['maxTouchPoints'] \
            if 'maxTouchPoints' in payload \
            else None

        if "contexts" not in payload:
            raise ValueError("Missing required parameter: contexts")
        contexts = []
        for context in payload["contexts"]:
            contexts.append(get_browsing_context_id(context))
        if len(contexts) == 0:
            raise ValueError("At least one context must be provided")

        return await self.protocol.bidi_emulation.set_touch_override(
            max_touch_points, contexts)


class BidiEmulationSetViewportMetaOverrideAction:
    name = "bidi.emulation.set_viewport_meta_override"

    def __init__(self, logger, protocol):
        do_delayed_imports()
        self.logger = logger
        self.protocol = protocol

    async def __call__(self, payload):
        viewport_meta = payload['viewportMeta'] \
            if 'viewportMeta' in payload \
            else None

        if "contexts" not in payload:
            raise ValueError("Missing required parameter: contexts")
        contexts = []
        for context in payload["contexts"]:
            contexts.append(get_browsing_context_id(context))
        if len(contexts) == 0:
            raise ValueError("At least one context must be provided")

        return await self.protocol.bidi_emulation.set_viewport_meta_override(
            viewport_meta, contexts)


class BidiSessionSubscribeAction:
    name = "bidi.session.subscribe"

    def __init__(self, logger, protocol):
        do_delayed_imports()
        self.logger = logger
        self.protocol = protocol

    async def __call__(self, payload):
        events = payload["events"]
        contexts = None
        if "contexts" in payload and payload["contexts"] is not None:
            contexts = []
            for context in payload["contexts"]:
                contexts.append(get_browsing_context_id(context))
        return await self.protocol.bidi_events.subscribe(events, contexts)


class BidiUserAgentClientHintsSetClientHintsOverrideAction:
    name = "bidi.user_agent_client_hints.set_client_hints_override"

    def __init__(self, logger, protocol):
        do_delayed_imports()
        self.logger = logger
        self.protocol = protocol

    async def __call__(self, payload):
        client_hints = payload.get("clientHints", None)

        contexts = payload.get("contexts", None)
        if contexts is not None:
            contexts = [get_browsing_context_id(context) for context in contexts]
        return await self.protocol.bidi_user_agent_client_hints.set_client_hints_override(
            client_hints, contexts)


class BidiSessionUnsubscribeAction:
    name = "bidi.session.unsubscribe"

    def __init__(self, logger, protocol):
        do_delayed_imports()
        self.logger = logger
        self.protocol = protocol

    async def __call__(self, payload):
        subscriptions = payload["subscriptions"]
        if len(subscriptions) == 0:
            raise ValueError("At least one subscription ID should be provided")

        return await self.protocol.bidi_events.unsubscribe(
            subscriptions=subscriptions)


class BidiBrowserSetFileDialogBehaviorAction:
    name = "bidi.browser.set_file_dialog_behavior"

    def __init__(self, logger, protocol):
        do_delayed_imports()
        self.logger = logger
        self.protocol = protocol

    async def __call__(self, payload):
        if not isinstance(payload, Mapping) or "fileDialogBehavior" not in payload:
            raise ValueError("Missing required parameter: fileDialogBehavior")

        file_dialog_behavior = payload["fileDialogBehavior"]
        user_contexts = (
            payload["userContexts"]
            if "userContexts" in payload
            else webdriver.bidi.undefined.UNDEFINED
        )
        return await self.protocol.bidi_browser.set_file_dialog_behavior(
            file_dialog_behavior, user_contexts)


class BidiPermissionsSetPermissionAction:
    name = "bidi.permissions.set_permission"

    def __init__(self, logger, protocol):
        do_delayed_imports()
        self.logger = logger
        self.protocol = protocol

    async def __call__(self, payload):
        descriptor = payload['descriptor']
        state = payload['state']
        origin = payload['origin']
        embedded_origin = payload.get('embeddedOrigin')
        return await self.protocol.bidi_permissions.set_permission(descriptor,
                                                                   state,
                                                                   origin,
                                                                   embedded_origin)


class BidiDigitalCredentialsSetVirtualWalletBehaviorAction:
    name = "set_virtual_wallet_behavior"

    def __init__(self, logger, protocol):
        do_delayed_imports()
        self.logger = logger
        self.protocol = protocol

    async def __call__(self, payload):
        context = get_browsing_context_id(payload["context"])
        return await self.execute(context, payload)

    async def execute(self, context: str, payload: Mapping[str, Any]) -> Any:
        action = payload["action"]
        protocol = payload.get("protocol")
        response = payload.get("response")
        self.logger.debug("Setting virtual wallet behavior to %s" % action)
        return await self.protocol.digital_credentials.set_virtual_wallet_behavior(action, protocol, response, context)


async_actions = [
    BidiBluetoothHandleRequestDevicePrompt,
    BidiBluetoothSimulateAdapterAction,
    BidiBluetoothDisableSimulationAction,
    BidiBluetoothSimulatePreconnectedPeripheralAction,
    BidiBluetoothSimulateGattConnectionResponseAction,
    BidiBluetoothSimulateGattDisconnectionAction,
    BidiBluetoothSimulateGattMtuChangeAction,
    BidiBluetoothSimulateServiceAction,
    BidiBluetoothSimulateCharacteristicAction,
    BidiBluetoothSimulateCharacteristicResponseAction,
    BidiBluetoothSimulateDescriptorAction,
    BidiBluetoothSimulateDescriptorResponseAction,
    BidiBrowserSetFileDialogBehaviorAction,
    BidiBrowsingContextSetViewportAction,
    BidiEmulationSetGeolocationOverrideAction,
    BidiEmulationSetLocaleOverrideAction,
    BidiEmulationSetMediaFeaturesOverrideAction,
    BidiEmulationSetScreenOrientationOverrideAction,
    BidiEmulationSetScrollbarTypeOverrideAction,
    BidiEmulationSetTextLayoutModeOverrideAction,
    BidiEmulationSetTouchOverrideAction,
    BidiEmulationSetViewportMetaOverrideAction,
    BidiUserAgentClientHintsSetClientHintsOverrideAction,
    BidiPermissionsSetPermissionAction,
    BidiSessionSubscribeAction,
    BidiSessionUnsubscribeAction,
    BidiPermissionsSetPermissionAction,
    BidiDigitalCredentialsSetVirtualWalletBehaviorAction]
