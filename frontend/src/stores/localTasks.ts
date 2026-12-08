/**
 * 本地文件的后台任务：浏览器上传、复制 / 移动 / 压缩、解压、pkg 安装（以及校验，只在自己的弹窗里显示）
 *
 * 放在全局：切换页面任务不丢，右下角的任务按钮（TaskFab）随时能看到。
 * 发起任务的界面（本地文件页、文件选择弹窗）只管发起，进度和结束提示都在这里。
 * 任务结束改动了文件时 `changed` 加一，正在看文件列表的界面据此刷新。
 */

import { defineStore } from 'pinia'
import { computed, reactive, ref, watch } from 'vue'
import { ElMessage, ElMessageBox } from 'element-plus'
import {
  cancelArchiveJob, cancelFileJob, listArchiveJobs, listFileJobs, listPkgJobs, startExtract, uploadLocalFile, withScope,
  type ArchiveJob, type FileJob, type PkgInstallJob,
} from '@/api/localFiles'
import { formatFileSize } from '@/api/filesystem'
import { formatETA } from '@/utils/backupStatus'

export interface UploadItem { id: number; name: string; size: number; loaded: number; done: boolean; error: string }

/** 结束的本地任务记录（任务面板「已完成」里看），存在浏览器里 */
export interface TaskRecord { id: string; verb: string; name: string; status: 'done' | 'failed' | 'cancelled'; error?: string; at: number }

export const JOB_VERB: Record<string, string> = { copy: '复制', move: '移动', zip: '压缩' }

const baseName = (p: string) => p.split(/[\\/]/).pop() || p

export function stageText(stage: string): string {
  return ({
    transferring: '传输中', downloading: '下载中', installing: '安装中', copying: '复制中',
    queued: '排队中', preparing: '准备中', paused: '已暂停', playable: '可以游玩', completed: '已完成',
  } as Record<string, string>)[stage.toLowerCase()] ?? (stage ? '安装中' : '') // 主机报的其他英文阶段统一算安装中
}

export function jobPercent(j: { status: string; done_bytes: number; total_bytes: number } | null | undefined): number {
  if (!j) return 0
  if (j.status === 'done') return 100
  return j.total_bytes > 0 ? Math.floor((j.done_bytes / j.total_bytes) * 100) : 0
}

interface ExtractTarget { dir: string; folder: string }

export const useLocalTasksStore = defineStore('localTasks', () => {
  /** 任务结束改动了文件：文件列表据此刷新 */
  const changed = ref(0)
  const touched = () => { changed.value++ }

  // ===== 速度：相邻两次采样的字节差，指数平滑免得数字乱跳 =====
  const speeds = reactive<Record<string, { bytes: number; at: number; speed: number }>>({})

  function sampleSpeed(job: { id: string; done_bytes: number }) {
    const now = Date.now()
    const prev = speeds[job.id]
    if (!prev) {
      speeds[job.id] = { bytes: job.done_bytes, at: now, speed: 0 }
      return
    }
    const dt = (now - prev.at) / 1000
    if (dt < 0.5) return
    const instant = Math.max(0, job.done_bytes - prev.bytes) / dt
    prev.speed = prev.speed ? prev.speed * 0.7 + instant * 0.3 : instant
    prev.bytes = job.done_bytes
    prev.at = now
  }

  /** 速度 · 剩余时间 */
  function speedText(id: string, done: number, total: number): string {
    const v = speeds[id]?.speed ?? 0
    if (v <= 0) return '计算中…' // 还没有两次采样，先占位
    return total > done ? `${formatFileSize(v)}/s · 剩余 ${formatETA(total - done, v)}` : `${formatFileSize(v)}/s`
  }

  // 点了「完成」的任务不再显示。后端还留着记录（payload 重启才清空），所以记在浏览器里，刷新后也不出现。
  // ponytail: id 只增不删，每个任务几十字节，攒到几千个才值得清理
  const DISMISSED_KEY = 'localFiles.dismissedTasks'
  const dismissed = reactive(new Set<string>(JSON.parse(localStorage.getItem(DISMISSED_KEY) || '[]')))
  watch(dismissed, () => localStorage.setItem(DISMISSED_KEY, JSON.stringify([...dismissed])))

  // 任务记录：最新的在前，最多留 200 条
  const HISTORY_KEY = 'tasks.history'
  const history = ref<TaskRecord[]>(JSON.parse(localStorage.getItem(HISTORY_KEY) || '[]'))
  watch(history, v => localStorage.setItem(HISTORY_KEY, JSON.stringify(v)), { deep: true })
  function record(id: string, verb: string, name: string, status: TaskRecord['status'], error?: string | null) {
    if (history.value.some(h => h.id === id)) return
    history.value = [{ id, verb, name, status, error: error || undefined, at: Math.floor(Date.now() / 1000) }, ...history.value].slice(0, 200)
  }
  const clearHistory = () => { history.value = [] }
  const removeRecord = (id: string) => { history.value = history.value.filter(h => h.id !== id) }

  // ===== 解压：压缩包路径 → 进行中的任务 =====
  const extracting = reactive<Record<string, ArchiveJob>>({})
  // 每个压缩包这次的范围和位置，要密码重试时沿用
  const extractCtx: Record<string, { scopeAll: boolean; target?: ExtractTarget }> = {}
  // 结束的解压留在任务栏：成功的 3 秒后自己消失（同安装），失败的留着看原因，点「关闭」移走
  const finishedExtracts = ref<ArchiveJob[]>([])
  const extractJobs = computed(() => [...Object.values(extracting), ...finishedExtracts.value])
  const dropFinished = (id: string) => { finishedExtracts.value = finishedExtracts.value.filter(j => j.id !== id) }
  let extractTimer: ReturnType<typeof setInterval> | undefined

  async function extract(path: string, password: string | undefined, scopeAll: boolean, target?: ExtractTarget) {
    extractCtx[path] = { scopeAll, target }
    try {
      const id = await withScope(scopeAll, () => startExtract(path, password, target?.dir, target?.folder))
      extracting[path] = {
        id, archive: path, status: 'running', dest: null, error: null, error_code: null, done_bytes: 0, total_bytes: 0,
      }
      extractTimer ??= setInterval(pollExtracts, 1000)
    } catch (error: any) {
      ElMessage.error(error.message || '解压失败')
    }
  }

  async function cancelExtract(path: string) {
    const running = extracting[path]
    if (!running) return
    try {
      await ElMessageBox.confirm('取消解压？已解出的文件会被删除。', '取消解压', {
        confirmButtonText: '取消解压', cancelButtonText: '继续', type: 'warning',
      })
      await withScope(extractCtx[path]?.scopeAll ?? false, () => cancelArchiveJob(running.id))
    } catch { /* 继续解压 */ }
  }

  async function pollExtracts() {
    let jobs: ArchiveJob[]
    try {
      jobs = await listArchiveJobs()
    } catch {
      return
    }
    for (const [path, mine] of Object.entries(extracting)) {
      const job = jobs.find(j => j.id === mine.id)
      if (!job) { delete extracting[path]; continue }
      if (job.status === 'running') { extracting[path] = job; sampleSpeed(job); continue }
      delete extracting[path]
      delete speeds[job.id]
      finishExtract(path, job)
    }
    if (Object.keys(extracting).length === 0) {
      clearInterval(extractTimer)
      extractTimer = undefined
    }
  }

  async function finishExtract(path: string, job: ArchiveJob) {
    const name = baseName(path)
    const needPassword = job.error_code === 'password_required' || job.error_code === 'wrong_password'
    if (!needPassword) record(`ex${job.id}`, '解压', name, job.status === 'done' ? 'done' : job.status === 'cancelled' ? 'cancelled' : 'failed', job.error)
    if (job.status === 'done') {
      ElMessage.success(`已解压到 ${job.dest?.split(/[\\/]/).pop()}`)
      finishedExtracts.value.push(job)
      setTimeout(() => dropFinished(job.id), 3000)
      touched()
    } else if (job.status === 'cancelled') {
      ElMessage.info('已取消解压')
    } else if (needPassword) {
      try {
        const { value } = await ElMessageBox.prompt(
            job.error_code === 'wrong_password' ? '密码错误，请重新输入' : '这个压缩包需要密码',
            `解压 ${name}`,
            { confirmButtonText: '解压', cancelButtonText: '取消', inputType: 'password' },
        )
        const ctx = extractCtx[path]
        await extract(path, value, ctx?.scopeAll ?? false, ctx?.target)
      } catch { /* 不解压了 */ }
    } else {
      ElMessage.error(job.error || '解压失败')
      finishedExtracts.value.push(job)
    }
  }

  // ===== 后台任务（复制 / 移动 / 压缩 / 校验） =====
  const opJobs = ref<FileJob[]>([])
  // 列在任务面板里的：复制 / 移动 / 压缩（校验在自己的弹窗里）
  const pasteJobs = computed(() => opJobs.value.filter(j => j.kind in JOB_VERB && !dismissed.has(j.id)))
  let opTimer: ReturnType<typeof setInterval> | undefined

  function trackJob(id: string, kind: FileJob['kind'], title: string): FileJob {
    opJobs.value.unshift({ id, kind, title, status: 'running', result: null, error: null, done_bytes: 0, total_bytes: 0 })
    opTimer ??= setInterval(pollOpJobs, 1000)
    return opJobs.value[0]
  }

  async function pollOpJobs() {
    let jobs: FileJob[]
    try {
      jobs = await listFileJobs()
    } catch {
      return
    }
    for (const mine of opJobs.value) {
      if (mine.status !== 'running') continue
      const job = jobs.find(j => j.id === mine.id)
      if (!job) {
        Object.assign(mine, { status: 'failed', error: '任务不见了（程序重启过？）' })
        continue
      }
      Object.assign(mine, job)
      if (job.status === 'running') sampleSpeed(job)
      else finishOpJob(mine)
    }
    if (!opJobs.value.some(j => j.status === 'running')) {
      clearInterval(opTimer)
      opTimer = undefined
    }
  }

  function finishOpJob(j: FileJob) {
    delete speeds[j.id]
    if (j.kind in JOB_VERB) {
      const verb = JOB_VERB[j.kind]
      record(`op${j.id}`, verb, j.title, j.status === 'done' ? 'done' : j.status === 'cancelled' ? 'cancelled' : 'failed', j.error)
      if (j.status === 'done') ElMessage.success(`${verb}完成`)
      else if (j.status === 'cancelled') ElMessage.info(`已取消${verb}，没完成的部分已清理`)
      touched()
    }
    // 成功 / 取消的过几秒从列表消失，失败的留着看原因
    if (j.status !== 'failed') setTimeout(() => { opJobs.value = opJobs.value.filter(x => x !== j) }, 3000)
  }

  const cancelJob = (id: string) => cancelFileJob(id)

  // ===== pkg 安装：有进行中的就每 2 秒问一次（后端每次查系统的安装状态） =====
  const installJobs = ref<PkgInstallJob[]>([])
  const shownInstalls = computed(() => installJobs.value.filter(j => !dismissed.has(j.id)))
  let installTimer: ReturnType<typeof setInterval> | undefined

  async function pollInstalls() {
    try {
      installJobs.value = await listPkgJobs()
    } catch {
      installJobs.value = [] // 非 PS5 版没有这个接口
    }
    for (const j of installJobs.value) {
      if (j.status === 'running') sampleSpeed(j)
      else {
        delete speeds[j.id]
        if (j.status === 'done' || j.status === 'failed') record(`in${j.id}`, '安装', j.name, j.status, j.error)
      }
      // 装好的显示 3 秒「完成」后自己消失，不用再点
      if (j.status === 'done' && !dismissed.has(j.id)) setTimeout(() => dismissed.add(j.id), 3000)
    }
    if (!installJobs.value.some(j => j.status === 'running')) {
      clearInterval(installTimer)
      installTimer = undefined
    }
  }

  function watchInstalls() {
    pollInstalls()
    installTimer ??= setInterval(pollInstalls, 2000)
  }

  // ===== 上传（浏览器 → 主机），一次传一个 =====
  const uploads = ref<UploadItem[]>([])
  const uploadAborts = new Map<number, AbortController>()
  let uploadSeq = 0
  let uploadChain = Promise.resolve()

  function upload(dir: string, files: File[], scopeAll: boolean) {
    for (const file of files) {
      const item = reactive<UploadItem>({ id: ++uploadSeq, name: file.name, size: file.size, loaded: 0, done: false, error: '' })
      uploads.value.push(item)
      const abort = new AbortController()
      uploadAborts.set(item.id, abort)
      uploadChain = uploadChain.then(async () => {
        if (abort.signal.aborted) return // 排队时就取消了
        try {
          await withScope(scopeAll, () => uploadLocalFile(dir, file, loaded => {
            item.loaded = loaded
            sampleSpeed({ id: `up${item.id}`, done_bytes: loaded })
          }, abort.signal))
          item.loaded = item.size
          item.done = true
          record(`up${item.id}-${Date.now()}`, '上传', item.name, 'done')
          touched()
          // 成功的几秒后从列表里消失，失败的留着看原因
          setTimeout(() => { uploads.value = uploads.value.filter(u => u !== item) }, 3000)
        } catch (error: any) {
          if (!abort.signal.aborted) {
            item.error = error.message || '上传失败'
            record(`up${item.id}-${Date.now()}`, '上传', item.name, 'failed', item.error)
          }
        } finally {
          uploadAborts.delete(item.id)
        }
      })
    }
  }

  const dropUpload = (item: UploadItem) => { uploads.value = uploads.value.filter(x => x !== item) }

  /** 取消上传（正在传的断开，排队的不再传），从列表移走 */
  function cancelUpload(item: UploadItem) {
    uploadAborts.get(item.id)?.abort()
    uploadAborts.delete(item.id)
    delete speeds[`up${item.id}`]
    dropUpload(item)
    record(`up${item.id}-${Date.now()}`, '上传', item.name, 'cancelled')
    ElMessage.info(`已取消上传 ${item.name}`)
  }

  // ===== 汇总 =====
  const taskCount = computed(() => uploads.value.length + pasteJobs.value.length + extractJobs.value.length + shownInstalls.value.length)
  const runningCount = computed(() =>
    uploads.value.filter(u => !u.done && !u.error).length +
    pasteJobs.value.filter(j => j.status === 'running').length +
    Object.keys(extracting).length +
    shownInstalls.value.filter(j => j.status === 'running').length)

  // 打开 / 刷新页面时接上还在后台跑的任务
  let started = false
  async function start() {
    if (started) return
    started = true
    watchInstalls()
    try {
      for (const job of await listArchiveJobs()) {
        if (job.status === 'running') extracting[job.archive] = job
      }
      if (Object.keys(extracting).length > 0) extractTimer ??= setInterval(pollExtracts, 1000)
    } catch { /* 拿不到就算了 */ }
    try {
      for (const job of await listFileJobs()) {
        if (job.status === 'running' && job.kind in JOB_VERB && !opJobs.value.some(j => j.id === job.id)) {
          opJobs.value.push(job)
        }
      }
      if (opJobs.value.some(j => j.status === 'running')) opTimer ??= setInterval(pollOpJobs, 1000)
    } catch { /* 同上 */ }
  }

  return {
    changed, dismissed, speedText, history, clearHistory, removeRecord, record,
    extracting, extractJobs, extract, cancelExtract, dropFinished,
    opJobs, pasteJobs, trackJob, cancelJob,
    installJobs, shownInstalls, watchInstalls,
    uploads, upload, dropUpload, cancelUpload,
    taskCount, runningCount, start,
  }
})
