import { mount } from 'svelte';
import './styles/tokens.css';
import './styles/base.css';
import App from './App.svelte';
import { installLinkInterceptor } from './lib/router.svelte';

installLinkInterceptor();

const app = mount(App, { target: document.getElementById('app')! });

export default app;
