import '@fontsource-variable/inter';
import { createApp } from 'vue';

import App from './App.vue';
import Mini from './Mini.vue';
import './styles.css';
import { initializeAppearance } from './appearance';

initializeAppearance();

createApp(window.location.hash === '#mini' ? Mini : App).mount('#app');
