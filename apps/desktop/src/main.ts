import { mount } from "svelte";
import App from "./App.svelte";
import "./lib/fluent.css";
import { initLanguage } from "./lib/i18n.svelte";

const target = document.getElementById("app");
if (!target) throw new Error("#app missing");

await initLanguage();

export default mount(App, { target });
