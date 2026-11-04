// ESLint's own rules only, so `npx eslint .` runs with nothing installed in this folder (no plugin, no @eslint/js).

const worker = {
  Request: "readonly",
  Response: "readonly",
  URL: "readonly",
  TextEncoder: "readonly",
  TextDecoder: "readonly",
  crypto: "readonly",
  fetch: "readonly",
};
const node = { ...worker, ReadableStream: "readonly", setTimeout: "readonly", console: "readonly", process: "readonly" };

const rules = {
  "no-undef": "error",
  "no-unused-vars": ["error", { args: "after-used", caughtErrors: "none" }],
  "no-unreachable": "error",
  "no-dupe-keys": "error",
  "no-duplicate-case": "error",
  "no-fallthrough": "error",
  "no-self-compare": "error",
  "no-constant-condition": ["error", { checkLoops: false }],
  "no-control-regex": "error",
  "no-useless-escape": "error",
  "no-shadow": "error",
  "no-var": "error",
  "prefer-const": "error",
  eqeqeq: "error",
  "no-implicit-coercion": ["error", { allow: ["!!"] }],
};

export default [
  { ignores: [".desloppify/**", "node_modules/**"] },
  { files: ["src/**/*.js"], languageOptions: { ecmaVersion: 2024, sourceType: "module", globals: worker }, rules },
  { files: ["test/**/*.mjs", "*.js"], languageOptions: { ecmaVersion: 2024, sourceType: "module", globals: node }, rules },
];
