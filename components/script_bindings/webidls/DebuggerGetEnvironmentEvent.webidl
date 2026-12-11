/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */
// skip-unless CARGO_FEATURE_DEVTOOLS
// This interface is entirely internal to Servo, and should not be accessible to
// web pages.
[Exposed=DebuggerGlobalScope]
interface DebuggerGetEnvironmentEvent : Event {
    readonly attribute DOMString? frameActorId;
    readonly attribute PipelineId? pipelineId;
};

partial interface DebuggerGlobalScope {
    DOMString? registerEnvironmentActor(
        PipelineIdInit pipelineId,
        DOMString? workerId,
        EnvironmentInfo result,
        DOMString? parent,
        optional DOMString? actor = null
    );
    undefined getEnvironmentResult(
        DOMString environmentActorId
    );
};

dictionary EnvironmentInfo {
    DOMString type_;
    DOMString scopeKind;
    DOMString functionDisplayName;
    required DOMString serializedBindings;
    DOMString serializedObject;
};
