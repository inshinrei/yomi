import init, { start } from "./probe.js";

await init();

self.onmessage = (event) => {
  const [cmd, profile] = event.data;
  start(cmd, profile, (report) => {
    self.postMessage(report);
  });
};

self.postMessage("ready");
