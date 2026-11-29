// Model a loaded runner by adding delay before each real SDK CLI invocation.
const childProcess = require("node:child_process");
const { syncBuiltinESMExports } = require("node:module");
const { sep } = require("node:path");

const spawnSync = childProcess.spawnSync;
const delayCell = new Int32Array(new SharedArrayBuffer(4));
childProcess.spawnSync = function (command, args, options) {
  if (command === process.execPath && args?.[0]?.endsWith(`${sep}dist${sep}cli.js`)) {
    Atomics.wait(delayCell, 0, 0, 425);
  }
  return spawnSync(command, args, options);
};
syncBuiltinESMExports();
