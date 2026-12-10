import { mount } from "svelte";
import "./design/tokens.css";
import "./design/themes.css";
import "./design/glass.css";
import "./design/shell.css";
import App from "./App.svelte";
mount(App, { target: document.getElementById("app")! });
