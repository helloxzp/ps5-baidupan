import { defineConfig } from 'vite'
import vue from '@vitejs/plugin-vue'
import { fileURLToPath, URL } from 'node:url'
import { readFileSync } from 'node:fs'
import { execSync } from 'node:child_process'

// 版本号唯一来源：package.json。编译期注入到全局常量 __APP_VERSION__，
// 前端界面统一引用它，避免在多个组件里硬编码版本号。
const pkg = JSON.parse(
    readFileSync(fileURLToPath(new URL('./package.json', import.meta.url)), 'utf-8')
)

// 编译时的提交号，有未提交改动时加 -dirty：同一个版本号下也能分清是哪次编译的 payload
function gitBuild(): string {
  if (process.env.BAIDU_PS5_BUILD) return process.env.BAIDU_PS5_BUILD // ps5/build.sh 给的，和后端一致
  try {
    const hash = execSync('git rev-parse --short HEAD').toString().trim()
    const dirty = execSync('git status --porcelain').toString().trim() ? '-dirty' : ''
    return hash + dirty
  } catch {
    return 'unknown'
  }
}

// 开发预览时后端地址，默认本机；预览 PS5 上的数据：BACKEND=192.168.123.31:18888 npm run dev
const backend = process.env.BACKEND || '127.0.0.1:18888'

// https://vitejs.dev/config/
export default defineConfig({
  define: {
    __APP_VERSION__: JSON.stringify(pkg.version),
    __APP_BUILD__: JSON.stringify(gitBuild())
  },
  plugins: [vue()],
  resolve: {
    alias: {
      '@': fileURLToPath(new URL('./src', import.meta.url))
    }
  },
  build: {
    // 保持 Vite 6 的默认浏览器目标（Vite 7+ 默认提到 chrome111/safari16.4），老浏览器照常能开
    target: ['es2020', 'edge88', 'firefox78', 'chrome87', 'safari14'],
    rolldownOptions: {
      output: {
        // 拆分大体积第三方依赖，避免全部打进单个 index chunk（原 ~1.2MB，触发
        // Vite 500KB 警告）。vue 全家桶与 element-plus 各自成块，利于浏览器并行
        // 加载与长效缓存（业务代码改动不会让 vendor chunk 失效）。
        // Vite 8（Rolldown）不再支持 manualChunks 的对象写法，改用 codeSplitting.groups。
        codeSplitting: {
          groups: [
            { name: 'vue', test: /[\\/]node_modules[\\/](vue|@vue|vue-router|pinia)[\\/]/ },
            { name: 'element-plus', test: /[\\/]node_modules[\\/](element-plus|@element-plus)[\\/]/ }
          ]
        }
      }
    }
  },
  server: {
    port: 5173,
    proxy: {
      '/api': {
        target: `http://${backend}`,
        changeOrigin: true
      },
      '/ws': {
        target: `ws://${backend}`,
        ws: true,
        changeOrigin: true,
        // 去掉 /ws 前缀，转发为 /api/v1/ws
        rewrite: (path) => path.replace(/^\/ws/, '')
      },
      // 兼容直接访问 /api/v1/ws（部分场景可能未走 /ws 前缀）
      '/api/v1/ws': {
        target: `ws://${backend}`,
        ws: true,
        changeOrigin: true
      }
    }
  }
})

