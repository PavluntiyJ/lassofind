import { mount } from "svelte";
import "../lib/fluent.css";
import Drawer from "./Drawer.svelte";

const target = document.getElementById("app");
if (!target) throw new Error("#app missing");

export default mount(Drawer, { target });
