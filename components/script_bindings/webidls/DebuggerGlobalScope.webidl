/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */
// skip-unless CARGO_FEATURE_DEVTOOLS
// This interface is entirely internal to Servo, and should not be accessible to
// web pages.
[Global=DebuggerGlobalScope, Exposed=DebuggerGlobalScope]
interface DebuggerGlobalScope: GlobalScope {
    undefined notifyNewSource(NotifyNewSource args);
    DOMString? registerObjectActor(
        PipelineIdInit pipelineId,
        DOMString? workerId,
        DOMString serializedValue
    );
    undefined setGetFunctionParameterNamesCallback(GetFunctionParameterNames callback);
};

// Returns the parameter names of a debuggee function, using the Debugger API.
callback GetFunctionParameterNames = sequence<DOMString> (any function);

dictionary NotifyNewSource {
    required PipelineIdInit pipelineId;
    required DOMString? workerId;
    required unsigned long spidermonkeyId;
    required DOMString url;
    required DOMString? urlOverride;
    required DOMString text;
    required DOMString? introductionType;
};

dictionary PipelineIdInit {
    required unsigned long namespaceId;
    required unsigned long index;
};

dictionary DebuggerSourceLocation {
    required unsigned long line;
    required unsigned long column;
};
