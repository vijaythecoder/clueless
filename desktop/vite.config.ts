import vue from '@vitejs/plugin-vue';
import { defineConfig } from 'vite';

export default defineConfig({
    plugins: [vue()],
    clearScreen: false,
    server: {
        host: '127.0.0.1',
        port: 1420,
        strictPort: true,
    },
});
