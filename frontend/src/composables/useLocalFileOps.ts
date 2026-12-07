import { ref, reactive, computed, watch, onMounted, onUnmounted, toValue, type MaybeRefOrGetter } from 'vue'
import { ElMessage, ElMessageBox } from 'element-plus'
import {
  deleteLocalFiles, isArchiveName, isPkgName, installPkg, listPkgJobs, uploadLocalFile, downloadLocalFile, renameLocalFile, localFileUrl,
  startExtract, listArchiveJobs, cancelArchiveJob, startZip, withScope, mkdirLocal, statLocal, chmodLocal, startHash, startPaste,
  listFileJobs, cancelFileJob,
  type ArchiveJob, type FileEntry, type StatInfo, type FileJob, type PkgInstallJob, type ZipLevel,
} from '@/api/localFiles'
import { formatFileSize } from '@/api/filesystem'
import { formatETA } from '@/utils/backupStatus'

// 本地文件的各种操作（下载、预览、解压、安装、重命名、剪切复制粘贴、压缩、属性、校验、删除、新建、上传）
// 和它们的任务进度、弹窗状态。本地文件页和下载管理的「打开文件夹」共用，界面在 components/localFiles/LocalFileOps.vue

// 本地路径的分隔符随系统而定：Windows 是 \，类 Unix 是 /，两种都要能拆
const PATH_SEPARATOR_RE = /[\\/]/
export const baseName = (p: string) => p.split(PATH_SEPARATOR_RE).pop() || p

// 系统目录范围下只有 /data、/user、/mnt/usbN、/mnt/extN 里能改动（同后端 writable）
export function inUserArea(path: string, strict: boolean): boolean {
  const parts = path.split('/').filter(Boolean)
  let rootLen: number
  if (parts[0] === 'data' || parts[0] === 'user') rootLen = 1
  else if (parts[0] === 'mnt' && /^(usb|ext)\d+$/.test(parts[1] ?? '')) rootLen = 2
  else return false
  return strict ? parts.length > rootLen : parts.length >= rootLen
}

// ===== 预览（图片 / 文本） =====
const IMAGE_EXT = /\.(png|jpe?g|gif|webp|bmp|svg|ico|avif)$/i
const TEXT_EXT = /\.(txt|log|md|json|xml|ya?ml|toml|ini|conf|cfg|csv|nfo|srt|ass|vtt|sh|py|js|ts|html?|css|bat|lua)$/i
const PREVIEW_LIMIT = 1024 * 1024

export function previewKind(row: FileEntry): 'image' | 'text' | null {
  if (row.entryType !== 'file') return null
  if (IMAGE_EXT.test(row.name)) return 'image'
  if (TEXT_EXT.test(row.name)) return 'text'
  return null
}

export type OpCommand =
  | 'download' | 'preview' | 'extract' | 'install' | 'rename' | 'cut' | 'copy' | 'zip' | 'props' | 'md5' | 'crc32' | 'delete'

export interface OpMenuItem { key: OpCommand; label: string; divided?: boolean; danger?: boolean }

interface UploadItem { id: number; name: string; size: number; loaded: number; done: boolean; error: string }

export interface LocalFileOpsOptions {
  /** 当前所在目录：新建、上传、粘贴都放这里 */
  dir: MaybeRefOrGetter<string>
  /** 当前目录里已有的名字，给解压的默认文件夹名避开重名 */
  names: MaybeRefOrGetter<string[]>
  /** true = 系统目录范围（整个文件系统，只有用户区可改），false = 下载目录 */
  scopeAll: MaybeRefOrGetter<boolean>
  /** 操作改动了当前目录，列表要重新加载 */
  onRefresh: () => void
}

export function useLocalFileOps(opts: LocalFileOpsOptions) {
  // 每次调用接口都带上自己的范围，不依赖别处设的全局状态
  const api = <T>(fn: () => T): T => withScope(toValue(opts.scopeAll), fn)
  const refresh = () => opts.onRefresh()

  const readOnly = computed(() => toValue(opts.scopeAll) && !inUserArea(toValue(opts.dir), false))
  const canModify = (row: { path: string }) => !toValue(opts.scopeAll) || inUserArea(row.path, true)

  // ===== 一键解压：压缩包路径 → 进行中的任务 =====
  const extracting = reactive<Record<string, ArchiveJob>>({})
  let pollTimer: ReturnType<typeof setInterval> | undefined

  // 任务速度（解压 / 复制 / 移动）：相邻两次轮询的字节差，指数平滑免得数字乱跳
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

  function extractLabel(row: FileEntry): string {
    return extracting[row.path] ? '解压中' : '解压'
  }

  /** 速度 · 剩余时间 */
  function speedText(id: string, done: number, total: number): string {
    const v = speeds[id]?.speed ?? 0
    if (v <= 0) return '计算中…' // 还没有两次采样，先占位
    return total > done ? `${formatFileSize(v)}/s · 剩余 ${formatETA(total - done, v)}` : `${formatFileSize(v)}/s`
  }

  // 结束的解压留在任务栏：成功的 3 秒后自己消失（同安装），失败的留着看原因，点「关闭」移走
  const finishedExtracts = ref<ArchiveJob[]>([])
  const extractJobs = computed(() => [...Object.values(extracting), ...finishedExtracts.value])
  const dropFinished = (id: string) => { finishedExtracts.value = finishedExtracts.value.filter(j => j.id !== id) }

  // ===== 后台任务（复制 / 移动 / 校验）进度 =====
  const opJobs = ref<FileJob[]>([])
  // 点了「完成」的任务不再显示。后端还留着记录（payload 重启才清空），所以记在浏览器里，刷新后也不出现。
  // ponytail: id 只增不删，每个任务几十字节，攒到几千个才值得清理
  const DISMISSED_KEY = 'localFiles.dismissedTasks'
  const dismissed = reactive(new Set<string>(JSON.parse(localStorage.getItem(DISMISSED_KEY) || '[]')))
  watch(dismissed, () => localStorage.setItem(DISMISSED_KEY, JSON.stringify([...dismissed])))
  const JOB_VERB: Record<string, string> = { copy: '复制', move: '移动', zip: '压缩' }
  // 列在任务面板里的：复制 / 移动 / 压缩（校验在自己的弹窗里）
  const pasteJobs = computed(() => opJobs.value.filter(j => j.kind in JOB_VERB && !dismissed.has(j.id)))
  let opTimer: ReturnType<typeof setInterval> | undefined

  // ===== 上传（按钮 / 拖拽），一次传一个 =====
  const uploads = ref<UploadItem[]>([])
  let uploadSeq = 0
  let uploadChain = Promise.resolve()

  // pkg 安装进度：有进行中的就每 2 秒问一次（后端每次查系统的安装状态）
  const installJobs = ref<PkgInstallJob[]>([])
  const shownInstalls = computed(() => installJobs.value.filter(j => !dismissed.has(j.id)))
  let installTimer: ReturnType<typeof setInterval> | undefined

  const taskCount = computed(() => uploads.value.length + pasteJobs.value.length + extractJobs.value.length + shownInstalls.value.length)
  const runningCount = computed(() =>
    uploads.value.filter(u => !u.done && !u.error).length +
    pasteJobs.value.filter(j => j.status === 'running').length +
    extractJobs.value.length +
    installJobs.value.filter(j => j.status === 'running').length)

  async function pollInstalls() {
    try {
      installJobs.value = await listPkgJobs()
    } catch {
      installJobs.value = [] // 非 PS5 版没有这个接口
    }
    for (const j of installJobs.value) {
      if (j.status === 'running') sampleSpeed(j)
      else delete speeds[j.id]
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

  function stageText(stage: string): string {
    return ({
      transferring: '传输中', downloading: '下载中', installing: '安装中', copying: '复制中',
      queued: '排队中', preparing: '准备中', paused: '已暂停', playable: '可以游玩', completed: '已完成',
    } as Record<string, string>)[stage] ?? stage
  }

  // 任务列表两个以上时默认折叠，只显示一个（优先进行中的），点标题展开
  const tasksCollapsed = ref(localStorage.getItem('localFiles.tasksCollapsed') !== '0') // 默认折叠
  const showOneTask = computed(() => taskCount.value > 1 && tasksCollapsed.value)
  // 折叠时显示的那个任务：第一个进行中的，都结束了就显示第一个
  const oneTaskKey = computed(() => {
    const all = [
      ...uploads.value.map(u => ({ key: `up${u.id}`, running: !u.done && !u.error })),
      ...pasteJobs.value.map(j => ({ key: `op${j.id}`, running: j.status === 'running' })),
      ...extractJobs.value.map(j => ({ key: `ex${j.id}`, running: j.status === 'running' })),
      ...shownInstalls.value.map(j => ({ key: `in${j.id}`, running: j.status === 'running' })),
    ]
    return (all.find(t => t.running) ?? all[0])?.key ?? ''
  })
  function toggleTasks() {
    tasksCollapsed.value = !tasksCollapsed.value
    localStorage.setItem('localFiles.tasksCollapsed', tasksCollapsed.value ? '1' : '0')
  }

  // ===== 删除 =====
  async function confirmDelete(items: FileEntry[]) {
    const count = items.length
    const paths = items.map(f => f.path)
    const what = count === 1 ? `「${items[0].name}」` : `选中的 ${count} 个文件/文件夹`
    try {
      await ElMessageBox.confirm(
          `确定要删除${what}吗？此操作不可恢复！`,
          '确认删除',
          {
            confirmButtonText: '删除',
            cancelButtonText: '取消',
            type: 'warning',
            beforeClose: async (action, instance, done) => {
              if (action !== 'confirm') { done(); return }
              instance.confirmButtonLoading = true
              instance.confirmButtonText = '删除中...'
              try {
                const result = await api(() => deleteLocalFiles(paths))
                done()
                if (result.failed_paths.length > 0) {
                  const busy = Object.values(extracting).length > 0 ? '（正在解压的文件夹 / 压缩包要先取消解压）' : ''
                  ElMessage.warning(`成功删除 ${result.deleted_count} 个，失败 ${result.failed_paths.length} 个${busy}`)
                } else {
                  ElMessage.success(`成功删除 ${result.deleted_count} 个文件/文件夹`)
                }
                refresh()
              } catch (error: any) {
                done()
                ElMessage.error(error.message || '删除失败')
              } finally {
                instance.confirmButtonLoading = false
              }
            }
          }
      )
    } catch {
      // 用户取消
    }
  }

  // ===== 解压 =====
  // 解压弹窗：默认解到压缩包所在目录、和压缩包同名的文件夹；当前目录里已有同名的先在界面上避开（后端也会再避一次）
  const extractForm = reactive({ visible: false, picking: false, path: '', dir: '', folder: '' })
  // 每个压缩包这次选的位置，要密码重试时沿用
  const extractTargets: Record<string, { dir: string; folder: string }> = {}

  function defaultFolderName(name: string): string {
    let stem = name.replace(/\.(7z\.001|zip|7z|rar)$/i, '').replace(/\.part\d+$/i, '').trim()
    if (!stem) stem = '解压'
    const taken = new Set(toValue(opts.names))
    let folder = stem
    for (let i = 2; taken.has(folder); i++) folder = `${stem} (${i})`
    return folder
  }

  async function submitExtract() {
    const target = { dir: extractForm.dir.trim(), folder: extractForm.folder.trim() }
    extractTargets[extractForm.path] = target
    extractForm.visible = false
    await startExtractJob(extractForm.path, undefined, target)
  }

  async function handleExtract(row: { path: string; name: string }) {
    const running = extracting[row.path]
    if (running) {
      try {
        await ElMessageBox.confirm('取消解压？已解出的文件会被删除。', '取消解压', {
          confirmButtonText: '取消解压', cancelButtonText: '继续', type: 'warning',
        })
        await api(() => cancelArchiveJob(running.id))
      } catch { /* 继续解压 */ }
      return
    }
    const dir = row.path.replace(/\/[^/]*$/, '') || '/'
    Object.assign(extractForm, { visible: true, path: row.path, dir, folder: defaultFolderName(row.name) })
  }

  async function startExtractJob(path: string, password: string | undefined, target?: { dir: string; folder: string }) {
    try {
      const id = await api(() => startExtract(path, password, target?.dir, target?.folder))
      extracting[path] = {
        id, archive: path, status: 'running', dest: null, error: null, error_code: null, done_bytes: 0, total_bytes: 0,
      }
      pollTimer ??= setInterval(pollJobs, 1000)
    } catch (error: any) {
      ElMessage.error(error.message || '解压失败')
    }
  }

  async function pollJobs() {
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
      finishJob(path, job)
    }
    if (Object.keys(extracting).length === 0) {
      clearInterval(pollTimer)
      pollTimer = undefined
    }
  }

  async function finishJob(path: string, job: ArchiveJob) {
    const name = baseName(path)
    if (job.status === 'done') {
      ElMessage.success(`已解压到 ${job.dest?.split(PATH_SEPARATOR_RE).pop()}`)
      finishedExtracts.value.push(job)
      setTimeout(() => dropFinished(job.id), 3000)
      refresh()
    } else if (job.status === 'cancelled') {
      ElMessage.info('已取消解压')
    } else if (job.error_code === 'password_required' || job.error_code === 'wrong_password') {
      try {
        const { value } = await ElMessageBox.prompt(
            job.error_code === 'wrong_password' ? '密码错误，请重新输入' : '这个压缩包需要密码',
            `解压 ${name}`,
            { confirmButtonText: '解压', cancelButtonText: '取消', inputType: 'password' },
        )
        await startExtractJob(path, value, extractTargets[path])
      } catch { /* 不解压了 */ }
    } else {
      ElMessage.error(job.error || '解压失败')
      finishedExtracts.value.push(job)
    }
  }

  // 刷新页面后接上还在后台跑的解压任务
  async function resumeRunningJobs() {
    try {
      for (const job of await listArchiveJobs()) {
        if (job.status === 'running') extracting[job.archive] = job
      }
      if (Object.keys(extracting).length > 0) pollTimer ??= setInterval(pollJobs, 1000)
    } catch { /* 拿不到就算了，不影响列表 */ }
  }

  // ===== 上传 =====
  function upload(files: File[]) {
    if (readOnly.value) {
      ElMessage.warning('系统目录只读，不能上传到这里')
      return
    }
    const dir = toValue(opts.dir)
    for (const file of files) {
      const item = reactive<UploadItem>({ id: ++uploadSeq, name: file.name, size: file.size, loaded: 0, done: false, error: '' })
      uploads.value.push(item)
      uploadChain = uploadChain.then(async () => {
        try {
          await api(() => uploadLocalFile(dir, file, loaded => { item.loaded = loaded; sampleSpeed({ id: `up${item.id}`, done_bytes: loaded }) }))
          item.loaded = item.size
          item.done = true
          if (dir === toValue(opts.dir)) refresh()
          // 成功的几秒后从列表里消失，失败的留着看原因
          setTimeout(() => { uploads.value = uploads.value.filter(u => u !== item) }, 3000)
        } catch (error: any) {
          item.error = error.message || '上传失败'
        }
      })
    }
  }

  /** 弹出系统的选文件框，选好就上传 */
  function pickUpload() {
    const input = document.createElement('input')
    input.type = 'file'
    input.multiple = true
    input.onchange = () => upload(Array.from(input.files || []))
    input.click()
  }

  function drop(e: DragEvent) {
    // 只收文件，拖进来的文件夹（size 0 且没有类型）跳过
    const files = Array.from(e.dataTransfer?.files || []).filter(f => f.size > 0 || f.type)
    if (files.length === 0) {
      ElMessage.warning('只支持拖入文件，不支持文件夹')
      return
    }
    upload(files)
  }

  // ===== 预览 =====
  const preview = reactive({ visible: false, loading: false, name: '', path: '', size: 0, kind: 'text' as 'image' | 'text', url: '', text: '', truncated: false })

  async function openPreview(row: FileEntry) {
    const kind = previewKind(row)
    if (!kind) return
    Object.assign(preview, { visible: true, name: row.name, path: row.path, size: row.size ?? 0, kind, url: api(() => localFileUrl(row.path, true)), text: '', truncated: false })
    if (kind === 'image') return
    preview.loading = true
    try {
      const resp = await fetch(preview.url, { headers: { Range: `bytes=0-${PREVIEW_LIMIT - 1}` } })
      if (!resp.ok) throw new Error(`HTTP ${resp.status}`)
      const bytes = await resp.arrayBuffer()
      preview.truncated = (row.size ?? 0) > PREVIEW_LIMIT
      // UTF-8 解不通（乱码多）就按 GBK
      const utf8 = new TextDecoder('utf-8').decode(bytes)
      const bad = (utf8.match(/�/g) || []).length
      preview.text = bad > 10 ? new TextDecoder('gbk').decode(bytes) : utf8
    } catch (error: any) {
      preview.text = `读取失败：${error.message || error}`
    } finally {
      preview.loading = false
    }
  }

  const download = (path: string) => api(() => downloadLocalFile(path))

  // ===== 重命名 =====
  async function handleRename(row: FileEntry) {
    let value: string
    try {
      ({ value } = await ElMessageBox.prompt('新名称', '重命名', {
        inputValue: row.name,
        confirmButtonText: '确定',
        cancelButtonText: '取消',
        inputValidator: (v: string) => (v.trim() && !/[\\/]/.test(v) ? true : '名称不能为空，也不能包含 / 或 \\'),
      }))
    } catch {
      return
    }
    if (value.trim() === row.name) return
    try {
      await api(() => renameLocalFile(row.path, value.trim()))
      ElMessage.success('已重命名')
      refresh()
    } catch (error: any) {
      ElMessage.error(error.message || '重命名失败')
    }
  }

  // ===== 安装 pkg 到本机 =====
  const installing = ref('')

  async function handleInstall(row: FileEntry) {
    try {
      await ElMessageBox.confirm(
          `把「${row.name}」安装到这台 PS5？安装由主机在后台进行，完成前请不要关闭本程序。`,
          '安装到本机',
          { confirmButtonText: '安装', cancelButtonText: '取消', type: 'info' },
      )
    } catch {
      return
    }
    installing.value = row.path
    try {
      ElMessage.success(await api(() => installPkg(row.path)))
      watchInstalls()
    } catch (error: any) {
      ElMessage.error({ message: error.message || '安装失败', duration: 8000 })
    } finally {
      installing.value = ''
    }
  }

  // ===== 新建文件夹 =====
  async function mkdir() {
    let value: string
    try {
      ({ value } = await ElMessageBox.prompt('文件夹名称', '新建文件夹', {
        confirmButtonText: '新建',
        cancelButtonText: '取消',
        inputValidator: (v: string) => (v.trim() && !/[\\/]/.test(v) ? true : '名称不能为空，也不能包含 / 或 \\'),
      }))
    } catch {
      return
    }
    try {
      await api(() => mkdirLocal(toValue(opts.dir), value.trim()))
      refresh()
    } catch (error: any) {
      ElMessage.error(error.message || '新建文件夹失败')
    }
  }

  // ===== 剪切 / 复制 / 粘贴 =====
  const clipboard = ref<{ mode: 'copy' | 'move'; items: { path: string; name: string }[] } | null>(null)
  const clipboardLabel = computed(() => {
    const items = clipboard.value?.items ?? []
    return items.length === 1 ? `「${items[0].name}」` : `${items.length} 项`
  })

  function setClipboard(m: 'copy' | 'move', items: FileEntry[]) {
    if (items.length === 0) return
    clipboard.value = { mode: m, items: items.map(i => ({ path: i.path, name: i.name })) }
  }

  async function paste() {
    const c = clipboard.value
    if (!c) return
    try {
      const id = await api(() => startPaste(c.items.map(i => i.path), toValue(opts.dir), c.mode))
      trackJob(id, c.mode, c.items.length === 1 ? c.items[0].name : `${c.items.length} 项`)
      if (c.mode === 'move') clipboard.value = null
    } catch (error: any) {
      ElMessage.error(error.message || '粘贴失败')
    }
  }

  function jobPercent(j: FileJob | null | undefined): number {
    if (!j) return 0
    if (j.status === 'done') return 100
    return j.total_bytes > 0 ? Math.floor((j.done_bytes / j.total_bytes) * 100) : 0
  }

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
    if (j.kind in JOB_VERB) {
      const verb = JOB_VERB[j.kind]
      if (j.status === 'done') ElMessage.success(`${verb}完成`)
      else if (j.status === 'cancelled') ElMessage.info(`已取消${verb}，没完成的部分已清理`)
      refresh()
    }
    // 成功 / 取消的过几秒从列表消失，失败的留着看原因
    if (j.status !== 'failed') setTimeout(() => { opJobs.value = opJobs.value.filter(x => x !== j) }, 3000)
  }

  const cancelJob = (id: string) => api(() => cancelFileJob(id))

  // ===== 压缩 =====
  // 默认存到同级文件夹，名字同原名 + .zip
  const zipForm = reactive({ visible: false, picking: false, source: '', name: '', dir: '', level: 'normal' as ZipLevel })

  function openZip(item: FileEntry) {
    const dir = item.path.replace(/\/[^/]*$/, '') || '/'
    Object.assign(zipForm, { visible: true, source: item.path, name: `${item.name}.zip`, dir })
  }

  async function submitZip() {
    const name = zipForm.name.trim()
    const dest = `${zipForm.dir.trim().replace(/\/+$/, '')}/${name}`
    try {
      const id = await api(() => startZip(zipForm.source, dest, zipForm.level))
      trackJob(id, 'zip', name)
      zipForm.visible = false
    } catch (error: any) {
      ElMessage.error(error.message || '压缩失败')
    }
  }

  // ===== 校验 =====
  const hashView = reactive({ visible: false, algo: 'md5' as 'md5' | 'crc32', name: '', job: null as FileJob | null })

  async function openHash(row: FileEntry, algo: 'md5' | 'crc32') {
    try {
      const id = await api(() => startHash(row.path, algo))
      Object.assign(hashView, { visible: true, algo, name: row.name, job: trackJob(id, algo, row.name) })
    } catch (error: any) {
      ElMessage.error(error.message || '校验失败')
    }
  }

  function onHashClosed() {
    if (hashView.job?.status === 'running') cancelJob(hashView.job.id)
  }

  /** 局域网 http 页面没有 navigator.clipboard，退回到 execCommand */
  function copyText(text: string) {
    if (navigator.clipboard && window.isSecureContext) {
      navigator.clipboard.writeText(text).then(() => ElMessage.success('已复制'))
      return
    }
    const ta = document.createElement('textarea')
    ta.value = text
    document.body.appendChild(ta)
    ta.select()
    document.execCommand('copy')
    ta.remove()
    ElMessage.success('已复制')
  }

  // ===== 属性与权限 =====
  const attr = reactive({ visible: false, loading: false, saving: false, info: null as StatInfo | null, bits: [] as boolean[], special: 0, octal: '', recursive: false })

  function applyMode(m: number) {
    attr.special = m & 0o7000
    attr.bits = Array.from({ length: 9 }, (_, i) => (m & (1 << (8 - i))) !== 0)
    attr.octal = (m & 0o7777).toString(8).padStart(3, '0')
  }

  function bitsToOctal() {
    const m = attr.bits.reduce((acc, on, i) => (on ? acc | (1 << (8 - i)) : acc), attr.special)
    attr.octal = m.toString(8).padStart(3, '0')
  }

  function octalToBits(v: string) {
    if (/^[0-7]{3,4}$/.test(v)) {
      const keep = attr.octal
      applyMode(parseInt(v, 8))
      attr.octal = keep
    }
  }

  async function loadAttr(path: string) {
    attr.loading = true
    try {
      attr.info = await api(() => statLocal(path))
      applyMode(attr.info.mode)
    } catch (error: any) {
      ElMessage.error(error.message || '读取属性失败')
      attr.visible = false
    } finally {
      attr.loading = false
    }
  }

  function openAttr(row: FileEntry) {
    Object.assign(attr, { visible: true, info: null, recursive: false })
    loadAttr(row.path)
  }

  async function saveMode() {
    if (!attr.info) return
    const info = attr.info
    attr.saving = true
    try {
      ElMessage.success(await api(() => chmodLocal(info.path, attr.octal, attr.recursive)))
      await loadAttr(info.path)
    } catch (error: any) {
      ElMessage.error(error.message || '修改权限失败')
    } finally {
      attr.saving = false
    }
  }

  // ===== 入口：菜单项和命令 =====
  /** 一个条目能做的操作（同本地文件页手机上的「更多」菜单），按文件类型和是否只读过滤 */
  function menuItems(item: FileEntry): OpMenuItem[] {
    const isFile = item.entryType === 'file'
    const modify = canModify(item)
    const items: (OpMenuItem | false)[] = [
      isFile && { key: 'download', label: '下载' },
      !!previewKind(item) && { key: 'preview', label: '预览' },
      isFile && isArchiveName(item.name) && { key: 'extract', label: extracting[item.path] ? '取消解压' : '解压' },
      isFile && isPkgName(item.name) && { key: 'install', label: '安装到本机' },
      modify && { key: 'rename', label: '重命名' },
      modify && { key: 'cut', label: '剪切' },
      { key: 'copy', label: '复制' },
      { key: 'zip', label: '压缩' },
      { key: 'props', label: '属性与权限' },
      isFile && { key: 'md5', label: 'MD5 校验' },
      isFile && { key: 'crc32', label: 'CRC32 校验' },
      modify && { key: 'delete', label: '删除', divided: true, danger: true },
    ]
    return items.filter((i): i is OpMenuItem => !!i)
  }

  function run(cmd: string, item: FileEntry) {
    if (cmd === 'download') download(item.path)
    else if (cmd === 'preview') openPreview(item)
    else if (cmd === 'extract') handleExtract(item)
    else if (cmd === 'install') handleInstall(item)
    else if (cmd === 'rename') handleRename(item)
    else if (cmd === 'cut') setClipboard('move', [item])
    else if (cmd === 'copy') setClipboard('copy', [item])
    else if (cmd === 'zip') openZip(item)
    else if (cmd === 'props') openAttr(item)
    else if (cmd === 'md5' || cmd === 'crc32') openHash(item, cmd)
    else if (cmd === 'delete') confirmDelete([item])
  }

  onMounted(() => {
    resumeRunningJobs()
    watchInstalls()
  })

  onUnmounted(() => {
    clearInterval(pollTimer)
    clearInterval(opTimer)
    clearInterval(installTimer)
  })

  // reactive 包一层：模板里 ops.xxx 直接拿到值，不用 .value
  return reactive({
    readOnly, canModify, menuItems, run, download, confirmDelete, mkdir, upload, pickUpload, drop,
    clipboard, clipboardLabel, setClipboard, paste,
    extracting, extractLabel, installing, handleExtract, extractForm, submitExtract,
    uploads, pasteJobs, extractJobs, shownInstalls, taskCount, runningCount, dismissed, dropFinished, JOB_VERB,
    tasksCollapsed, showOneTask, oneTaskKey, toggleTasks, speedText, stageText, jobPercent, cancelJob,
    preview, zipForm, submitZip, hashView, onHashClosed, copyText, attr, bitsToOctal, octalToBits, saveMode,
  })
}

export type LocalFileOps = ReturnType<typeof useLocalFileOps>
