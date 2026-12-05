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

        <el-table-column label="操作" width="220">
          <template #default="{ row }">
            <el-button
                v-if="row.entryType === 'file'"
                size="small"
                plain
                @click.stop="downloadLocalFile(row.path)"
            >下载</el-button>
            <el-button
                v-if="row.entryType === 'file' && isArchiveName(row.name)"
                size="small"
                :type="extracting[row.path] ? 'warning' : 'primary'"
                plain
                @click.stop="handleExtract(row)"
            >{{ extractLabel(row) }}</el-button>
            <el-button
                v-if="row.entryType === 'file' && isPkgName(row.name)"
                size="small"
                type="success"
                plain
                :loading="installing === row.path"
                @click.stop="handleInstall(row)"
            >安装</el-button>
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
            <el-button
                v-if="item.entryType === 'file'"
                size="small"
                plain
                @click.stop="downloadLocalFile(item.path)"
            >下载</el-button>
            <el-button
                v-if="item.entryType === 'file' && isArchiveName(item.name)"
                size="small"
                :type="extracting[item.path] ? 'warning' : 'primary'"
                plain
                @click.stop="handleExtract(item)"
            >{{ extractLabel(item) }}</el-button>
            <el-button
                v-if="item.entryType === 'file' && isPkgName(item.name)"
                size="small"
                type="success"
                plain
                :loading="installing === item.path"
                @click.stop="handleInstall(item)"
            >安装</el-button>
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
  listLocalFiles, deleteLocalFiles, isArchiveName, isPkgName, installPkg, uploadLocalFile, downloadLocalFile, startExtract, listArchiveJobs, cancelArchiveJob,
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

async function handleBatchDelete() {
  if (selectedFiles.value.length === 0) return
  const count = selectedFiles.value.length
  const paths = selectedFiles.value.map(f => f.path)
  try {
    await ElMessageBox.confirm(
        `确定要删除选中的 ${count} 个文件/文件夹吗？此操作不可恢复！`,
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
export { Folder, Document, Refresh, HomeFilled, Loading, Delete, Upload } from '@element-plus/icons-vue'
</script>

<style scoped lang="scss">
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
