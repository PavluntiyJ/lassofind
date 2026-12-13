import { mount } from "svelte";
import Drawer from "./Drawer.svelte";

const target = document.getElementById("app");
if (!target) throw new Error("#app missing");

export default mount(Drawer, { target });
