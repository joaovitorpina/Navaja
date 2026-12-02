import { mount } from 'svelte';
import App from './App.svelte';
import { runTool } from './lib/ipc';
import './app.css';

// End-to-end builds only: their front end is built with VITE_NAVAJA_E2E=1
// (ci.yml, scripts/cloud-setup.sh), so app/e2e/specs/raw-ipc.e2e.ts can call
// the real IPC client. In every other build Vite replaces the condition with
// false and the branch is dropped.
if (import.meta.env.VITE_NAVAJA_E2E === '1') {
  (window as Window & { __navajaE2E?: unknown }).__navajaE2E = { runTool };
}

const target = document.getElementById('app');
if (!target) {
  throw new Error('#app element missing from index.html');
}

export default mount(App, { target });
