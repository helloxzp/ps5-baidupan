import { defineConfig } from 'vitest/config'
import vue from '@vitejs/plugin-vue'
import { fileURLToPath } from 'node:url'

export default defineConfig({
  plugins: [vue()],
  test: {
    environment: 'happy-dom',
    globals: true,
  },
  // 部分测试用 ?raw 读后端源码树里的共用 fixture；Vite 6.4.2+ 默认拒绝根目录外的文件
  server: {
    fs: { allow: ['.', '../backend/src'] }
  },
  resolve: {
    alias: {
      '@': fileURLToPath(new URL('./src', import.meta.url))
    }
  }
})
