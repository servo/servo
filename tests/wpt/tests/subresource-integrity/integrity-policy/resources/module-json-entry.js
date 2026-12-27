import data from "dep-json" with { type: "json" };
window.ran = data.value === "json-dep";
