import { mount } from 'svelte';
import './app.css';
import App from './App.svelte';
import HubApp from './routes/hub/HubApp.svelte';
import { apply } from './lib/theme.svelte';
import { applyDensity } from './lib/density.svelte';

apply();
applyDensity();
// The hub (`loom hub serve`) serves this same app; under /hub it is the team board, with the hub's own API.
const Root = location.pathname.startsWith('/hub') ? HubApp : App;
mount(Root, { target: document.getElementById('app')! });
