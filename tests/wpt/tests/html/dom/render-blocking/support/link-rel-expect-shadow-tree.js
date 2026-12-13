const expectState = {
  shadowRoot: null,
  targetInserted: false,
  parsingFinished: false,
};

function addExpectLink(linkLocation) {
  const host = document.createElement("div");
  expectState.shadowRoot = host.attachShadow({mode: "open"});
  document.head.append(host);

  const link = document.createElement("link");
  link.setAttribute("rel", "expect");
  link.setAttribute("href", "#target");
  link.setAttribute("blocking", "render");
  if (linkLocation === "shadow" || linkLocation === "moved-out-of-shadow")
    expectState.shadowRoot.append(link);
  else
    document.head.append(link);

  if (linkLocation === "moved-into-shadow")
    expectState.shadowRoot.moveBefore(link, null);
  else if (linkLocation === "moved-out-of-shadow")
    document.head.moveBefore(link, null);
}

function insertTarget(targetLocation, insertion) {
  if (insertion === "script") {
    const target = document.createElement("div");
    target.id = "target";
    (targetLocation === "document" ? document.body : expectState.shadowRoot).append(target);
  } else if (targetLocation === "document") {
    document.write(`<div id="target"></div>`);
  } else {
    document.write(`<div><template shadowrootmode="open"><div id="target"></div></template></div>`);
  }
  expectState.targetInserted = true;
}

function testTargetUnblocksRendering(description) {
  const t = async_test(description);
  requestAnimationFrame(t.step_func_done(() => {
    assert_true(expectState.targetInserted, "Rendering waits for the target");
    assert_false(expectState.parsingFinished, "Inserting the target into the document tree unblocks rendering");
  }));
}

function testTargetDoesNotUnblockRendering(description) {
  const t = async_test(description);
  requestAnimationFrame(t.step_func_done(() => {
    assert_true(expectState.parsingFinished, "A target in a shadow tree does not unblock rendering");
  }));
}
