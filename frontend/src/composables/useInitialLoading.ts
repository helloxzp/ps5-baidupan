import { ref, watch, onBeforeUnmount } from 'vue'

/**
 * 页面首次加载的转圈：进页面（含浏览器刷新）立刻转圈，至少转 minMs（默认 300ms），且要等数据读完；
 * 转完之前 ready=false，配合容器上的 is-initial-loading 类把表头 / 列表 / 空状态藏起来，
 * 转完一次性显示，不会先看到空表头再跳。之后的加载：loading 为 true 时显示遮罩
 * （delayMs > 0 时延迟出现，读得快就不闪）。
 */
export function useInitialLoading(loading: () => boolean, opts: { minMs?: number; delayMs?: number } = {}) {
  const minMs = opts.minMs ?? 300
  const delayMs = opts.delayMs ?? 0
  const ready = ref(false)
  const showLoading = ref(true)
  let minPassed = false
  let delayTimer: ReturnType<typeof setTimeout> | undefined

  const finish = () => {
    ready.value = true
    showLoading.value = false
  }
  // 到点时请求通常已经发出；还在读就等 loading 变回 false
  const minTimer = setTimeout(() => {
    minPassed = true
    if (!loading()) finish()
  }, minMs)

  watch(loading, v => {
    if (!ready.value) {
      if (minPassed && !v) finish()
      return
    }
    clearTimeout(delayTimer)
    if (v && delayMs > 0) delayTimer = setTimeout(() => { showLoading.value = true }, delayMs)
    else showLoading.value = v
  })

  onBeforeUnmount(() => {
    clearTimeout(minTimer)
    clearTimeout(delayTimer)
  })

  return { ready, showLoading }
}
