import { ref, reactive, computed, watch, onMounted, toValue, type MaybeRefOrGetter } from 'vue'
import { ElMessage, ElMessageBox } from 'element-plus'
import {
  deleteLocalFiles, isArchiveName, isPkgName, installPkg, downloadLocalFile, renameLocalFile, localFileUrl,
  startZip, withScope, mkdirLocal, statLocal, chmodLocal, startHash, startPaste, PASTE_CONFLICT,
  type FileEntry, type StatInfo, type FileJob, type ZipLevel,
} from '@/api/localFiles'
import { useLocalTasksStore, jobPercent } from '@/stores/localTasks'

// 本地文件的各种操作（下载、预览、解压、安装、重命名、剪切复制粘贴、压缩、属性、校验、删除、新建、上传）
// 和弹窗状态。本地文件页和文件选择弹窗共用，界面在 components/localFiles/LocalFileOps.vue。
// 任务进度在全局的 stores/localTasks（右下角任务按钮里显示），这里只发起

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

  const tasks = useLocalTasksStore()
  const extracting = tasks.extracting
  const scope = () => toValue(opts.scopeAll)
  // 任务结束改动了文件（不管在哪发起的），列表重新加载
  watch(() => tasks.changed, refresh)
  onMounted(() => tasks.start())

  function extractLabel(row: FileEntry): string {
    return extracting[row.path] ? '解压中' : '解压'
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
    extractForm.visible = false
    await tasks.extract(extractForm.path, undefined, scope(), target)
  }

  async function handleExtract(row: { path: string; name: string }) {
    if (extracting[row.path]) {
      await tasks.cancelExtract(row.path)
      return
    }
    const dir = row.path.replace(/\/[^/]*$/, '') || '/'
    Object.assign(extractForm, { visible: true, path: row.path, dir, folder: defaultFolderName(row.name) })
  }

  // ===== 上传 =====
  function upload(files: File[]) {
    if (readOnly.value) {
      ElMessage.warning('系统目录只读，不能上传到这里')
      return
    }
    tasks.upload(toValue(opts.dir), files, scope())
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

  // 安装 pkg：名称和封面都可选，留空就不改（卡片照常用文件名、系统默认图）
  const installForm = reactive({ visible: false, path: '', fileName: '', name: '', icon: '', iconName: '' })

  function handleInstall(row: FileEntry) {
    Object.assign(installForm, { visible: true, path: row.path, fileName: row.name, name: '', icon: '', iconName: '' })
  }

  /** 选封面：只收 PNG / JPG，不超过 1 MB，读成 data URL 预览并随安装请求发出 */
  function pickInstallIcon(file: File) {
    if (!/^image\/(png|jpeg)$/.test(file.type)) {
      ElMessage.error('封面只支持 PNG 或 JPG 图片')
      return
    }
    if (file.size > 1024 * 1024) {
      ElMessage.error('封面图片不能超过 1 MB')
      return
    }
    const reader = new FileReader()
    reader.onload = () => {
      installForm.icon = String(reader.result || '')
      installForm.iconName = file.name
    }
    reader.readAsDataURL(file)
  }

  async function submitInstall() {
    const { path, name, icon } = installForm
    installForm.visible = false
    installing.value = path
    try {
      ElMessage.success(await api(() => installPkg(path, name.trim() || undefined, icon || undefined)))
      tasks.watchInstalls()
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

  async function paste(onConflict?: 'overwrite' | 'keep') {
    const c = clipboard.value
    if (!c) return
    try {
      const id = await api(() => startPaste(c.items.map(i => i.path), toValue(opts.dir), c.mode, onConflict))
      tasks.trackJob(id, c.mode, c.items.length === 1 ? c.items[0].name : `${c.items.length} 项`)
      if (c.mode === 'move') clipboard.value = null
    } catch (error: any) {
      if (error.code === PASTE_CONFLICT && !onConflict) return askPasteConflict(error.message)
      ElMessage.error(error.message || '粘贴失败')
    }
  }

  async function askPasteConflict(names: string) {
    try {
      await ElMessageBox.confirm(`这里已经有同名的：${names}`, '有重名', {
        confirmButtonText: '覆盖',
        cancelButtonText: '保留两者',
        distinguishCancelAndClose: true,
        type: 'warning',
      })
      await paste('overwrite')
    } catch (action) {
      if (action === 'cancel') await paste('keep') // 点了「保留两者」；关掉对话框 = 不粘贴
    }
  }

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
      tasks.trackJob(id, 'zip', name)
      zipForm.visible = false
    } catch (error: any) {
      ElMessage.error(error.message || '压缩失败')
    }
  }

  // ===== 校验 =====
  const hashView = reactive({ visible: false, algo: 'md5' as 'md5' | 'crc32' | 'verify', name: '', job: null as FileJob | null })

  async function openHash(row: { path: string; name: string }, algo: 'md5' | 'crc32' | 'verify') {
    try {
      const id = await api(() => startHash(row.path, algo))
      Object.assign(hashView, { visible: true, algo, name: row.name, job: tasks.trackJob(id, algo, row.name) })
    } catch (error: any) {
      ElMessage.error(error.message || '校验失败')
    }
  }

  function onHashClosed() {
    if (hashView.job?.status === 'running') tasks.cancelJob(hashView.job.id)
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

  // reactive 包一层：模板里 ops.xxx 直接拿到值，不用 .value
  return reactive({
    readOnly, canModify, menuItems, run, download, confirmDelete, mkdir, upload, pickUpload, drop,
    clipboard, clipboardLabel, setClipboard, paste,
    extracting, extractLabel, installing, handleExtract, extractForm, submitExtract,
    installForm, pickInstallIcon, submitInstall,
    jobPercent,
    preview, zipForm, submitZip, hashView, openHash, onHashClosed, copyText, attr, bitsToOctal, octalToBits, saveMode,
  })
}

export type LocalFileOps = ReturnType<typeof useLocalFileOps>
