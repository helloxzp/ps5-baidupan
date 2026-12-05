import { createApp } from 'vue'
import { createPinia } from 'pinia'
import ElementPlus from 'element-plus'
import zhCn from 'element-plus/es/locale/lang/zh-cn'
import 'element-plus/dist/index.css'
import * as ElementPlusIconsVue from '@element-plus/icons-vue'

import App from './App.vue'
import router from './router'
import './styles/main.scss'
import './styles/mobile.scss'

const app = createApp(App)
const pinia = createPinia()

// 注册所有 Element Plus 图标
for (const [key, component] of Object.entries(ElementPlusIconsVue)) {
  app.component(key, component)
}

app.use(pinia)
app.use(router)
// 组件内置文案（确定/取消、No Data、分页等）默认是英文
app.use(ElementPlus, { locale: zhCn })

// 初始化 Web 认证 Store（在 pinia 安装后）
import { useWebAuthStore } from './stores/webAuth'
const webAuthStore = useWebAuthStore()
webAuthStore.initialize()

app.mount('#app')

