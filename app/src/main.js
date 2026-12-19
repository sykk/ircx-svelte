import { mount } from 'svelte';
import App from './App.svelte';
import './app.css';

// Until the saved appearance loads, follow the desktop's light or dark.
document.documentElement.dataset.scheme = matchMedia('(prefers-color-scheme: light)').matches ? 'light' : 'dark';

mount(App, { target: document.getElementById('app') });
