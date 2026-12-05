<template>
  <div class="files-container" :class="{ 'is-mobile': isMobile }">
    <!-- 面包屑导航 -->
    <div class="breadcrumb-bar">
      <el-breadcrumb separator="/">
        <el-breadcrumb-item :class="{ 'is-last': pathParts.length === 0 }">
          <span class="crumb-link" @click="navigateToDir('')">
            <el-icon>
              <HomeFilled/>
            </el-icon>
            <span v-if="!isMobile">下载目录</span>
          </span>
        </el-breadcrumb-item>
        <el-breadcrumb-item
            v-for="(part, index) in pathParts"
            :key="getPathUpTo(index)"
            :class="{ 'is-last': index === pathParts.length - 1 }"
        >
          <span class="crumb-link" @click="navigateToDir(getPathUpTo(index))">{{ part }}</span>
        </el-breadcrumb-item>
      </el-breadcrumb>

      <!-- PC端工具栏 -->
      <div v-if="!isMobile" class="toolbar-buttons">
        <el-button
            v-if="selectedFiles.length > 0"
            type="danger"
            :loading="batchDeleting"
            @click="handleBatchDelete"
        >
          <el-icon><Delete /></el-icon>
          删除 ({{ selectedFiles.length }})
        </el-button>
        <el-button type="primary" @click="fileInputRef?.click()">
          <el-icon><Upload /></el-icon>
          上传
        </el-button>
        <el-button type="primary" @click="refreshFileList">
          <el-icon><Refresh /></el-icon>
          刷新
        </el-button>
      </div>

      <!-- 移动端工具栏 -->
      <div v-else class="toolbar-buttons-mobile">
        <el-button type="primary" circle @click="fileInputRef?.click()">
          <el-icon><Upload /></el-icon>
        </el-button>
        <el-button type="primary" circle @click="refreshFileList">
          <el-icon><Refresh /></el-icon>
        </el-button>
      </div>
    </div>

    <input ref="fileInputRef" type="file" multiple hidden @change="handleFilePicked" />

    <!-- 上传进度 -->
    <div v-if="uploads.length > 0" class="upload-list">
      <div v-for="u in uploads" :key="u.id" class="upload-item">
        <span class="upload-name">{{ u.name }}</span>
        <el-progress
            :percentage="u.size ? Math.floor((u.loaded / u.size) * 100) : 100"
            :status="u.error ? 'exception' : u.done ? 'success' : undefined"
            :stroke-width="6"
            class="upload-progress"
        />
        <span v-if="u.error" class="upload-error">{{ u.error }}</span>
      </div>
    </div>

    <!-- 文件列表 -->
    <div
        class="file-list"
        @dragover.prevent="dragOver = true"
        @dragleave.prevent="dragOver = false"
        @drop.prevent="handleDrop"
        :class="{ 'has-mobile-batch-bar': isMobile && selectedFiles.length > 0, 'is-drag-over': dragOver }"
        ref="fileListRef"
        @scroll="handleScroll"
    >
      <!-- PC端表格视图 -->
      <el-table
          v-if="!isMobile"
          v-loading="loading"
          :data="fileList"
          style="width: 100%"
          @row-click="handleRowClick"
          @selection-change="handleSelectionChange"
          @sort-change="handleSortChange"
          :default-sort="{ prop: 'name', order: 'ascending' }"
          :row-class-name="getRowClassName"
      >
        <el-table-column type="selection" width="55" />
        <el-table-column label="文件名" min-width="400" prop="name" sortable="custom">
          <template #default="{ row }">
            <div class="file-name">
              <el-icon :size="20" class="file-icon">
                <Folder v-if="row.entryType === 'directory'"/>
                <Document v-else/>
              </el-icon>
              <span>{{ row.name }}</span>
            </div>
          </template>
        </el-table-column>

        <el-table-column label="大小" width="120" prop="size" sortable="custom">
          <template #default="{ row }">
            <span v-if="row.entryType === 'file'">{{ formatFileSize(row.size) }}</span>
            <span v-else>-</span>
          </template>
        </el-table-column>

        <el-table-column label="修改时间" width="180" prop="updatedAt" sortable="custom">
          <template #default="{ row }">
            {{ formatTime(row.updatedAt) }}
          </template>
        </el-table-column>

        <el-table-column label="操作" :width="actionColumnWidth" fixed="right" align="right" header-align="center">
          <template #default="{ row }">
            <div class="row-actions">
              <el-button v-if="row.entryType === 'file'" type="primary" size="small" @click.stop="downloadLocalFile(row.path)">下载</el-button>
              <el-button v-if="previewKind(row)" type="info" size="small" @click.stop="openPreview(row)">预览</el-button>
              <el-button
                  v-if="row.entryType === 'file' && isArchiveName(row.name)"
                  :type="extracting[row.path] ? 'warning' : 'primary'"
                  size="small"
                  plain
                  @click.stop="handleExtract(row)"
              >{{ extractLabel(row) }}</el-button>
              <el-button
                  v-if="row.entryType === 'file' && isPkgName(row.name)"
                  type="success"
                  size="small"
                  :loading="installing === row.path"
                  @click.stop="handleInstall(row)"
              >安装</el-button>
              <el-button type="warning" size="small" @click.stop="handleRename(row)">重命名</el-button>
              <el-button type="danger" size="small" @click.stop="confirmDelete([row])">删除</el-button>
            </div>
          </template>
        </el-table-column>
      </el-table>

      <!-- 移动端卡片视图 -->
      <div v-else class="mobile-file-list" v-loading="loading">
        <div
            v-for="item in fileList"
            :key="item.id"
            class="mobile-file-card"
            :class="{
              'is-folder': item.entryType === 'directory',
              'is-selected': isFileSelected(item),
            }"
            @click="handleRowClick(item)"
        >
          <el-checkbox
              class="file-card-checkbox"
              :model-value="isFileSelected(item)"
              @click.stop
              @change="() => toggleMobileSelect(item)"
          />
          <div class="file-card-main">
            <el-icon :size="36" class="file-card-icon" :color="item.entryType === 'directory' ? '#e6a23c' : '#409eff'">
              <Folder v-if="item.entryType === 'directory'"/>
              <Document v-else/>
            </el-icon>
            <div class="file-card-info">
              <div class="file-card-name">{{ item.name }}</div>
              <div class="file-card-meta">
                <span v-if="item.entryType === 'file'">{{ formatFileSize(item.size) }}</span>
                <span v-else>文件夹</span>
                <span class="meta-divider">·</span>
                <span>{{ formatTime(item.updatedAt) }}</span>
              </div>
            </div>
            <span v-if="extracting[item.path]" class="card-progress">{{ extractLabel(item) }}</span>
            <el-dropdown trigger="click" @command="(cmd: string) => handleCardCommand(cmd, item)" @click.stop>
              <el-button text circle @click.stop><el-icon><MoreFilled /></el-icon></el-button>
              <template #dropdown>
                <el-dropdown-menu>
                  <el-dropdown-item v-if="item.entryType === 'file'" command="download">下载</el-dropdown-item>
                  <el-dropdown-item v-if="previewKind(item)" command="preview">预览</el-dropdown-item>
                  <el-dropdown-item v-if="item.entryType === 'file' && isArchiveName(item.name)" command="extract">
                    {{ extracting[item.path] ? '取消解压' : '解压' }}
                  </el-dropdown-item>
                  <el-dropdown-item v-if="item.entryType === 'file' && isPkgName(item.name)" command="install">安装到本机</el-dropdown-item>
                  <el-dropdown-item command="rename">重命名</el-dropdown-item>
                  <el-dropdown-item command="delete" divided>删除</el-dropdown-item>
                </el-dropdown-menu>
              </template>
            </el-dropdown>
          </div>
        </div>
      </div>

      <!-- 加载更多提示 -->
      <div v-if="loadingMore" class="loading-more">
        <el-icon class="is-loading"><Loading /></el-icon>
        <span>加载中...</span>
      </div>
      <div v-else-if="!hasMore && fileList.length > 0" class="no-more">
        没有更多了
      </div>

      <!-- 空状态 -->
      <el-empty v-if="!loading && fileList.length === 0" description="当前目录为空"/>
    </div>

    <el-dialog v-model="preview.visible" :width="isMobile ? '95%' : '70%'" destroy-on-close class="preview-dialog">
      <template #header>
        <div class="preview-header">
          <div class="preview-header__icon" :class="`is-${preview.kind}`">
            <el-icon :size="20"><Picture v-if="preview.kind === 'image'" /><Document v-else /></el-icon>
          </div>
          <div class="preview-header__info">
            <div class="preview-header__name" :title="preview.name">{{ preview.name }}</div>
            <div class="preview-header__meta">{{ formatFileSize(preview.size) }} · {{ preview.kind === 'image' ? '图片' : '文本' }}</div>
          </div>
          <el-button type="primary" size="small" class="preview-header__action" @click="downloadLocalFile(preview.path)">
            <el-icon><Download /></el-icon><span>下载</span>
          </el-button>
        </div>
      </template>
      <div v-loading="preview.loading" class="preview-body">
        <img v-if="preview.kind === 'image'" :src="preview.url" :alt="preview.name" class="preview-image" />
        <pre v-else class="preview-text">{{ preview.text }}</pre>
      </div>
      <div v-if="preview.truncated" class="preview-note">文件较大，只显示前 1 MB</div>
    </el-dialog>

    <div
        v-if="isMobile && selectedFiles.length > 0"
        class="mobile-batch-bar"
    >
      <div class="mobile-batch-bar__meta">
        <span class="mobile-batch-bar__count">已选 {{ selectedFiles.length }} 项</span>
        <el-button class="mobile-batch-bar__select-all" text type="primary" size="small" @click="selectAllLoaded">全选</el-button>
        <el-button class="mobile-batch-bar__clear" text size="small" @click="clearMobileSelection">取消</el-button>
      </div>
      <div class="mobile-batch-bar__actions">
        <el-button
            class="mobile-batch-bar__delete"
            size="small"
            type="danger"
            :loading="batchDeleting"
            @click="handleBatchDelete"
        >删除</el-button>
      </div>
    </div>
  </div>
</template>

<script setup lang="ts">
import { ref, reactive, onMounted, onUnmounted, computed } from 'vue'
import { ElMessage, ElMessageBox } from 'element-plus'
import {
  listLocalFiles, deleteLocalFiles, isArchiveName, isPkgName, installPkg, uploadLocalFile, downloadLocalFile, renameLocalFile, localFileUrl, startExtract, listArchiveJobs, cancelArchiveJob,
  type ArchiveJob, type FileEntry, type SortField, type SortOrder,
} from '@/api/localFiles'
import { formatFileSize, formatTime } from '@/api/filesystem'
import { useIsMobile } from '@/utils/responsive'

const isMobile = useIsMobile()

const loading = ref(false)
const loadingMore = ref(false)
const fileList = ref<FileEntry[]>([])
const currentPath = ref('')
const rootPath = ref('')
const currentPage = ref(0)
const hasMore = ref(true)
// 排序状态（服务端排序：name/size/updated_at + 升降序）
const sortField = ref<SortField>('name')
const sortOrder = ref<SortOrder>('asc')
const fileListRef = ref<HTMLElement | null>(null)
const selectedFiles = ref<FileEntry[]>([])
const batchDeleting = ref(false)

// 本地路径的分隔符随系统而定：Windows 是 \，类 Unix 是 /，两种都要能拆
const PATH_SEPARATOR_RE = /[\\/]/

const pathParts = computed(() => {
  if (!currentPath.value || currentPath.value === rootPath.value) return []
  const relative = currentPath.value.startsWith(rootPath.value)
      ? currentPath.value.slice(rootPath.value.length)
      : currentPath.value
  return relative.split(PATH_SEPARATOR_RE).filter(p => p)
})

function getPathUpTo(index: number): string {
  const parts = pathParts.value.slice(0, index + 1)
  // 沿用根目录自身的分隔符，避免在 Windows 下拼出 D:\root/a/b 这种混合路径
  const separator = rootPath.value.includes('\\') ? '\\' : '/'
  const root = rootPath.value.replace(/[\\/]+$/, '')
  return root + separator + parts.join(separator)
}

async function loadFiles(path: string, append: boolean = false) {
  if (append) {
    loadingMore.value = true
  } else {
    loading.value = true
    currentPage.value = 0
    hasMore.value = true
  }

  try {
    const page = append ? currentPage.value : 0
    const data = await listLocalFiles(path, page, 100, sortField.value, sortOrder.value)

    if (append) {
      fileList.value = [...fileList.value, ...data.entries]
    } else {
      fileList.value = data.entries
      currentPath.value = data.currentPath
      if (!rootPath.value) {
        rootPath.value = data.currentPath
      }
      // 与桌面端 el-table 换数据后清空勾选一致（含切目录 / 刷新 / 排序）
      selectedFiles.value = []
    }

    hasMore.value = data.hasMore
    currentPage.value = data.page
  } catch (error: any) {
    ElMessage.error(error.message || '加载本地文件列表失败')
  } finally {
    loading.value = false
    loadingMore.value = false
  }
}

// 表头排序变化（服务端排序，重新从第一页加载）
const LOCAL_SORT_PROP_MAP: Record<string, SortField> = {
  name: 'name',
  size: 'size',
  updatedAt: 'updated_at',
}
function handleSortChange({ prop, order }: { prop: string; order: 'ascending' | 'descending' | null }) {
  // order 为 null（取消排序）时回退到默认：文件名升序
  sortField.value = order ? (LOCAL_SORT_PROP_MAP[prop] ?? 'name') : 'name'
  sortOrder.value = order === 'descending' ? 'desc' : 'asc'
  loadFiles(currentPath.value)
}

async function loadNextPage() {
  if (loadingMore.value || !hasMore.value) return
  currentPage.value++
  await loadFiles(currentPath.value, true)
}

function handleScroll(event: Event) {
  const target = event.target as HTMLElement
  const { scrollTop, scrollHeight, clientHeight } = target
  if (scrollHeight - scrollTop - clientHeight < 100) {
    loadNextPage()
  }
}

function navigateToDir(path: string) {
  loadFiles(path || '')
}

function refreshFileList() {
  loadFiles(currentPath.value || '')
}

function handleRowClick(row: FileEntry) {
  if (row.entryType === 'directory') {
    navigateToDir(row.path)
  }
}

function getRowClassName({ row }: { row: FileEntry }) {
  return row.entryType === 'directory' ? 'directory-row' : ''
}

function handleSelectionChange(selection: FileEntry[]) {
  selectedFiles.value = selection
}

function isFileSelected(item: FileEntry): boolean {
  return selectedFiles.value.some((f) => f.id === item.id)
}

function toggleMobileSelect(item: FileEntry) {
  const index = selectedFiles.value.findIndex((f) => f.id === item.id)
  if (index === -1) {
    selectedFiles.value = [...selectedFiles.value, item]
  } else {
    selectedFiles.value = selectedFiles.value.filter((_, i) => i !== index)
  }
}

function selectAllLoaded() {
  selectedFiles.value = [...fileList.value]
}

function clearMobileSelection() {
  selectedFiles.value = []
}

function handleBatchDelete() {
  if (selectedFiles.value.length === 0) return
  confirmDelete(selectedFiles.value)
}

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
              const result = await deleteLocalFiles(paths)
              done()
              if (result.failed_paths.length > 0) {
                ElMessage.warning(`成功删除 ${result.deleted_count} 个，失败 ${result.failed_paths.length} 个`)
              } else {
                ElMessage.success(`成功删除 ${result.deleted_count} 个文件/文件夹`)
              }
              selectedFiles.value = []
              await refreshFileList()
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

// ===== 一键解压：压缩包路径 → 进行中的任务 =====
const extracting = reactive<Record<string, ArchiveJob>>({})
let pollTimer: ReturnType<typeof setInterval> | undefined

function extractLabel(row: FileEntry): string {
  const job = extracting[row.path]
  if (!job) return '解压'
  return job.total_bytes > 0 ? `${Math.floor((job.done_bytes / job.total_bytes) * 100)}%` : '解压中'
}

async function handleExtract(row: FileEntry, password?: string) {
  const running = extracting[row.path]
  if (running) {
    try {
      await ElMessageBox.confirm('取消解压？已解出的文件会被删除。', '取消解压', {
        confirmButtonText: '取消解压', cancelButtonText: '继续', type: 'warning',
      })
      await cancelArchiveJob(running.id)
    } catch { /* 继续解压 */ }
    return
  }
  try {
    const id = await startExtract(row.path, password)
    extracting[row.path] = {
      id, archive: row.path, status: 'running', dest: null, error: null, error_code: null, done_bytes: 0, total_bytes: 0,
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
    if (job.status === 'running') { extracting[path] = job; continue }
    delete extracting[path]
    finishJob(path, job)
  }
  if (Object.keys(extracting).length === 0) {
    clearInterval(pollTimer)
    pollTimer = undefined
  }
}

async function finishJob(path: string, job: ArchiveJob) {
  const name = path.split(PATH_SEPARATOR_RE).pop() || path
  if (job.status === 'done') {
    ElMessage.success(`已解压到 ${job.dest?.split(PATH_SEPARATOR_RE).pop()}`)
    refreshFileList()
  } else if (job.status === 'cancelled') {
    ElMessage.info('已取消解压')
  } else if (job.error_code === 'password_required' || job.error_code === 'wrong_password') {
    try {
      const { value } = await ElMessageBox.prompt(
          job.error_code === 'wrong_password' ? '密码错误，请重新输入' : '这个压缩包需要密码',
          `解压 ${name}`,
          { confirmButtonText: '解压', cancelButtonText: '取消', inputType: 'password' },
      )
      await handleExtract({ path, name } as FileEntry, value)
    } catch { /* 不解压了 */ }
  } else {
    ElMessage.error(job.error || '解压失败')
  }
}

// ===== 上传（按钮 / 拖拽），一次传一个 =====
interface UploadItem { id: number; name: string; size: number; loaded: number; done: boolean; error: string }
const fileInputRef = ref<HTMLInputElement | null>(null)
const uploads = ref<UploadItem[]>([])
const dragOver = ref(false)
let uploadSeq = 0
let uploadChain = Promise.resolve()

function handleFilePicked(e: Event) {
  const input = e.target as HTMLInputElement
  enqueueUploads(Array.from(input.files || []))
  input.value = ''
}

function handleDrop(e: DragEvent) {
  dragOver.value = false
  // 只收文件，拖进来的文件夹（size 0 且没有类型）跳过
  const files = Array.from(e.dataTransfer?.files || []).filter(f => f.size > 0 || f.type)
  if (files.length === 0) {
    ElMessage.warning('只支持拖入文件，不支持文件夹')
    return
  }
  enqueueUploads(files)
}

function enqueueUploads(files: File[]) {
  const dir = currentPath.value || rootPath.value
  for (const file of files) {
    const item = reactive<UploadItem>({ id: ++uploadSeq, name: file.name, size: file.size, loaded: 0, done: false, error: '' })
    uploads.value.push(item)
    uploadChain = uploadChain.then(async () => {
      try {
        await uploadLocalFile(dir, file, loaded => { item.loaded = loaded })
        item.loaded = item.size
        item.done = true
        if (dir === currentPath.value) refreshFileList()
        // 成功的几秒后从列表里消失，失败的留着看原因
        setTimeout(() => { uploads.value = uploads.value.filter(u => u !== item) }, 3000)
      } catch (error: any) {
        item.error = error.message || '上传失败'
      }
    })
  }
}

// ===== 预览（图片 / 文本） =====
const IMAGE_EXT = /\.(png|jpe?g|gif|webp|bmp|svg|ico|avif)$/i
const TEXT_EXT = /\.(txt|log|md|json|xml|ya?ml|toml|ini|conf|cfg|csv|nfo|srt|ass|vtt|sh|py|js|ts|html?|css|bat|lua)$/i
const PREVIEW_LIMIT = 1024 * 1024

function previewKind(row: FileEntry): 'image' | 'text' | null {
  if (row.entryType !== 'file') return null
  if (IMAGE_EXT.test(row.name)) return 'image'
  if (TEXT_EXT.test(row.name)) return 'text'
  return null
}

const preview = reactive({ visible: false, loading: false, name: '', path: '', size: 0, kind: 'text' as 'image' | 'text', url: '', text: '', truncated: false })

async function openPreview(row: FileEntry) {
  const kind = previewKind(row)
  if (!kind) return
  Object.assign(preview, { visible: true, name: row.name, path: row.path, size: row.size ?? 0, kind, url: localFileUrl(row.path, true), text: '', truncated: false })
  if (kind === 'image') return
  preview.loading = true
  try {
    const resp = await fetch(preview.url, { headers: { Range: `bytes=0-${PREVIEW_LIMIT - 1}` } })
    if (!resp.ok) throw new Error(`HTTP ${resp.status}`)
    const bytes = await resp.arrayBuffer()
    preview.truncated = (row.size ?? 0) > PREVIEW_LIMIT
    // UTF-8 解不通（乱码多）就按 GBK
    const utf8 = new TextDecoder('utf-8').decode(bytes)
    const bad = (utf8.match(/\uFFFD/g) || []).length
    preview.text = bad > 10 ? new TextDecoder('gbk').decode(bytes) : utf8
  } catch (error: any) {
    preview.text = `读取失败：${error.message || error}`
  } finally {
    preview.loading = false
  }
}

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
    await renameLocalFile(row.path, value.trim())
    ElMessage.success('已重命名')
    refreshFileList()
  } catch (error: any) {
    ElMessage.error(error.message || '重命名失败')
  }
}

// 操作列宽度 = 当前列表里按钮最多那一行的实际宽度
// （小按钮 = 12px/字 + 左右内边距和边框 24px，按钮间距 8px，单元格内边距 24px，再留 16px 余量）
function actionLabels(row: FileEntry): string[] {
  const labels: string[] = []
  if (row.entryType === 'file') labels.push('下载')
  if (previewKind(row)) labels.push('预览')
  if (row.entryType === 'file' && isArchiveName(row.name)) labels.push('解压中')
  if (row.entryType === 'file' && isPkgName(row.name)) labels.push('安装')
  labels.push('重命名', '删除')
  return labels
}
const actionColumnWidth = computed(() => {
  const widest = Math.max(0, ...fileList.value.map(row => {
    const labels = actionLabels(row)
    return labels.reduce((w, l) => w + l.length * 12 + 24, 0) + (labels.length - 1) * 8
  }))
  return Math.max(widest + 40, 80)
})

function handleCardCommand(cmd: string, item: FileEntry) {
  if (cmd === 'download') downloadLocalFile(item.path)
  else if (cmd === 'preview') openPreview(item)
  else if (cmd === 'extract') handleExtract(item)
  else if (cmd === 'install') handleInstall(item)
  else if (cmd === 'rename') handleRename(item)
  else if (cmd === 'delete') confirmDelete([item])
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
    ElMessage.success(await installPkg(row.path))
  } catch (error: any) {
    ElMessage.error({ message: error.message || '安装失败', duration: 8000 })
  } finally {
    installing.value = ''
  }
}

onMounted(() => {
  loadFiles('')
})

onUnmounted(() => clearInterval(pollTimer))
</script>

<script lang="ts">
export { Folder, Document, Refresh, HomeFilled, Loading, Delete, Upload, MoreFilled, Picture, Download } from '@element-plus/icons-vue'
</script>

<style scoped lang="scss">
.row-actions {
  display: flex;
  justify-content: flex-end;
  gap: 8px;

  .el-button + .el-button {
    margin-left: 0;
  }
}

.card-progress {
  font-size: 12px;
  color: var(--el-color-warning);
  flex-shrink: 0;
}

.preview-header {
  display: flex;
  align-items: center;
  gap: 12px;
  min-width: 0;
  padding-right: 32px; // 给右上角的关闭按钮留位置

  &__icon {
    flex-shrink: 0;
    width: 36px;
    height: 36px;
    border-radius: 8px;
    display: flex;
    align-items: center;
    justify-content: center;
    color: var(--el-color-primary);
    background: var(--el-color-primary-light-9);

    &.is-image {
      color: var(--el-color-success);
      background: var(--el-color-success-light-9);
    }
  }

  &__info {
    flex: 1;
    min-width: 0;
  }

  &__name {
    font-size: 16px;
    font-weight: 600;
    color: var(--el-text-color-primary);
    line-height: 22px;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  &__meta {
    margin-top: 2px;
    font-size: 12px;
    color: var(--el-text-color-secondary);
  }

  &__action {
    flex-shrink: 0;

    .el-icon {
      margin-right: 4px;
    }
  }
}

.preview-body {
  min-height: 160px;
  max-height: 70vh;
  overflow: auto;
  display: flex;
  align-items: center;
  justify-content: center;
  border-radius: 8px;
  background: var(--el-fill-color-light);
  padding: 16px;
}

.preview-image {
  max-width: 100%;
  max-height: calc(70vh - 32px);
  border-radius: 4px;
  box-shadow: 0 2px 12px rgba(0, 0, 0, 0.08);
}

.preview-text {
  align-self: stretch;
  width: 100%;
  text-align: left;
  white-space: pre-wrap;
  word-break: break-all;
  font-family: ui-monospace, SFMono-Regular, Menlo, Consolas, monospace;
  font-size: 13px;
  line-height: 1.6;
  color: var(--el-text-color-primary);
  margin: 0;
}

.preview-note {
  margin-top: 8px;
  text-align: center;
  color: var(--el-text-color-secondary);
  font-size: 12px;
}

.upload-list {
  padding: 8px 20px;
  border-bottom: 1px solid #e0e0e0;
  max-height: 160px;
  overflow-y: auto;

  .upload-item {
    display: flex;
    align-items: center;
    gap: 12px;
    font-size: 13px;
  }

  .upload-name {
    flex: 0 1 40%;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .upload-progress {
    flex: 1;
  }

  .upload-error {
    color: var(--el-color-danger);
  }
}

.file-list.is-drag-over {
  outline: 2px dashed var(--el-color-primary);
  outline-offset: -6px;
}

.files-container {
  width: 100%;
  height: 100%;
  display: flex;
  flex-direction: column;
  background: white;
}

.breadcrumb-bar {
  display: flex;
  justify-content: space-between;
  align-items: center;
  padding: 16px 20px;
  border-bottom: 1px solid #e0e0e0;
  background: white;
  gap: 12px;

  // 同 FilesView：不依赖 :last-child 结构伪类，避免层级增删后分隔符残留 display:none
  :deep(.el-breadcrumb__item:not(.is-last) .el-breadcrumb__separator) {
    display: inline-block;
  }

  :deep(.el-breadcrumb__item.is-last .el-breadcrumb__separator) {
    display: none;
  }

  // 点击热区放在层级文字上，分隔符不参与点击
  .crumb-link {
    display: inline-flex;
    align-items: center;
  }

  // 非当前层级的路径可点击跳转，给出手型指针与悬停高亮
  :deep(.el-breadcrumb__item:not(.is-last)) .crumb-link {
    cursor: pointer;

    &:hover {
      color: var(--el-color-primary);
    }
  }

  .toolbar-buttons {
    display: flex;
    gap: 12px;
    flex-shrink: 0;
  }

  .toolbar-buttons-mobile {
    display: flex;
    gap: 8px;
    flex-shrink: 0;
  }
}

.file-list {
  flex: 1;
  padding: 20px;
  overflow: auto;
}

.loading-more {
  display: flex;
  justify-content: center;
  align-items: center;
  gap: 8px;
  padding: 16px;
  color: #909399;
  font-size: 14px;
}

.no-more {
  text-align: center;
  padding: 16px;
  color: #c0c4cc;
  font-size: 14px;
}

.file-name {
  display: flex;
  align-items: center;
  gap: 8px;
  cursor: pointer;

  .file-icon {
    flex-shrink: 0;
  }

  &:hover {
    color: #409eff;
  }
}

:deep(.directory-row) {
  cursor: pointer;

  &:hover {
    background-color: #f5f7fa;
  }
}

:deep(.el-table__row) {
  &:hover .file-name {
    color: #409eff;
  }
}

.is-mobile {
  .breadcrumb-bar {
    padding: 12px 16px;
    flex-wrap: wrap;
  }

  .file-list {
    padding: 12px;

    &.has-mobile-batch-bar {
      padding-bottom: 128px;
    }
  }
}

.mobile-batch-bar {
  position: fixed;
  left: 0;
  right: 0;
  bottom: calc(56px + env(safe-area-inset-bottom, 0px));
  z-index: 1001;
  display: flex;
  flex-direction: column;
  gap: 8px;
  padding: 10px 12px;
  background: var(--el-bg-color);
  border-top: 1px solid var(--el-border-color-lighter);
  box-shadow: 0 -6px 18px rgba(15, 23, 42, 0.08);
  box-sizing: border-box;

  &__meta {
    display: flex;
    align-items: center;
    min-width: 0;
    gap: 4px;
  }

  &__count {
    font-size: 13px;
    font-weight: 600;
    color: var(--el-text-color-primary);
    margin-right: 4px;
    flex-shrink: 0;
  }

  &__actions {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 6px;

    :deep(.el-button) {
      margin: 0;
    }
  }
}

.mobile-file-list {
  display: flex;
  flex-direction: column;
  gap: 8px;
}

.mobile-file-card {
  display: flex;
  align-items: center;
  justify-content: space-between;
  padding: 12px 12px 12px 10px;
  background: #f9f9f9;
  border-radius: 12px;
  cursor: pointer;
  transition: all 0.2s;

  &:active {
    background: #f0f0f0;
    transform: scale(0.98);
  }

  &.is-folder {
    background: #fffbf0;

    &:active {
      background: #fff3d9;
    }
  }

  &.is-selected {
    background: var(--el-color-primary-light-9);

    &:active {
      background: var(--el-color-primary-light-8);
    }

    &.is-folder {
      background: var(--el-color-primary-light-9);

      &:active {
        background: var(--el-color-primary-light-8);
      }
    }
  }

  .file-card-checkbox {
    flex-shrink: 0;
    margin-right: 8px;
    height: 22px;
  }

  .file-card-main {
    display: flex;
    align-items: center;
    gap: 12px;
    flex: 1;
    min-width: 0;
  }

  .file-card-icon {
    flex-shrink: 0;
  }

  .file-card-info {
    flex: 1;
    min-width: 0;
  }

  .file-card-name {
    font-size: 15px;
    font-weight: 500;
    color: #333;
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
    margin-bottom: 4px;
  }

  .file-card-meta {
    font-size: 12px;
    color: #909399;
    display: flex;
    align-items: center;
    gap: 4px;
    min-width: 0;
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;

    .meta-divider {
      color: #dcdfe6;
    }
  }
}

@media (max-width: 767px) {
  :deep(.el-dialog) {
    width: 92% !important;
    margin: 5vh auto !important;
  }
}
</style>
