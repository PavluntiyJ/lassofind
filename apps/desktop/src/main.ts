import { mount } from "svelte";
import App from "./App.svelte";
import "./lib/fluent.css";

const target = document.getElementById("app");
if (!target) throw new Error("#app missing");

export default mount(App, { target });
