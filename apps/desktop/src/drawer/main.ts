import { mount } from "svelte";
import "../lib/fluent.css";
import { initLanguage } from "../lib/i18n.svelte";
import Drawer from "./Drawer.svelte";

const target = document.getElementById("app");
if (!target) throw new Error("#app missing");

await initLanguage();

export default mount(Drawer, { target });
