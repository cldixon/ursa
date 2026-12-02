// The Ursa Web Shell's page: the bar and the terminal (App.svelte), mounted
// in the body. The engine starts connecting first, while the page and the
// terminal's fonts load.
import { mount } from "svelte";
import "@xterm/xterm/css/xterm.css";
import App from "./App.svelte";
import { startEngine } from "./lib/engine";

startEngine();
mount(App, { target: document.body });
