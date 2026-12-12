<template>
  <div class="files-container" :class="{ 'is-mobile': isMobile }">
    <!-- 面包屑导航 -->
    <div class="breadcrumb-bar">
      <div class="nav-left">
      <el-radio-group v-model="mode" class="mode-switch" @change="switchMode">
        <el-radio-button value="downloads">下载目录</el-radio-button>
        <!-- 已在系统目录时再点一下：下拉选磁盘（/data、外接盘） -->
        <el-dropdown ref="volumeMenuRef" trigger="contextmenu" class="volume-dropdown" popper-class="volume-menu" @command="openVolume">
          <el-radio-button value="all" @click="onAllModeClick">
            系统目录<el-icon class="volume-arrow"><ArrowDown /></el-icon>
          </el-radio-button>
          <template #dropdown>
            <el-dropdown-menu>
              <el-dropdown-item v-if="volumes.length === 0" disabled>{{ volumesError || '读取中…' }}</el-dropdown-item>
              <el-dropdown-item v-for="v in volumes" :key="v.path" :command="v.path" class="volume-item">
                <span class="volume-path">{{ volumeName(v.path) }}</span>
                <span class="volume-free">剩余 {{ formatFileSize(v.free_bytes) }} / {{ formatFileSize(v.total_bytes) }}</span>
              </el-dropdown-item>
            </el-dropdown-menu>
          </template>
        </el-dropdown>
      </el-radio-group>
      <el-icon class="crumb-folder"><FolderOpened /></el-icon>
      <!-- 路径和右侧按钮等目录加载出来再显示（占位不变），否则刷新时会先闪「根目录」和只读状态的按钮 -->
      <el-breadcrumb separator="/" :class="{ 'path-expanded': pathExpanded }" :style="pendingStyle">
        <el-breadcrumb-item :class="{ 'is-last': pathParts.length === 0 }">
          <span class="crumb-link" @click="navigateToDir('')">{{ mode === 'all' ? '根目录' : '下载目录' }}</span>
        </el-breadcrumb-item>
        <el-breadcrumb-item
            v-for="(part, index) in pathParts"
            :key="getPathUpTo(index)"
            :class="{ 'is-last': index === pathParts.length - 1 }"
        >
          <!-- 手机上路径只占一行；点当前这一级展开 / 收起完整路径 -->
          <span
              class="crumb-link"
              @click="isMobile && index === pathParts.length - 1 ? (pathExpanded = !pathExpanded) : navigateToDir(getPathUpTo(index))"
          >{{ part }}</span>
        </el-breadcrumb-item>
      </el-breadcrumb>
      </div>

      <!-- PC端工具栏 -->
      <div v-if="!isMobile" class="toolbar-buttons" :style="pendingStyle">
        <el-tag v-if="ops.readOnly" type="info" class="readonly-tag" disable-transitions>系统目录 · 只读</el-tag>
        <template v-if="selectedFiles.length > 0">
          <el-button v-if="!ops.readOnly" type="warning" @click="ops.setClipboard('move', selectedFiles)">
            <el-icon><Scissor /></el-icon>
            剪切
          </el-button>
          <el-button type="warning" @click="ops.setClipboard('copy', selectedFiles)">
            <el-icon><CopyDocument /></el-icon>
            复制
          </el-button>
          <el-button
              v-if="!ops.readOnly"
              type="danger"
              :loading="batchDeleting"
              @click="handleBatchDelete"
          >
            <el-icon><Delete /></el-icon>
            删除 ({{ selectedFiles.length }})
          </el-button>
        </template>
        <el-button v-if="!ops.readOnly" type="primary" @click="ops.mkdir">
          <el-icon><FolderAdd /></el-icon>
          新建文件夹
        </el-button>
        <el-button v-if="!ops.readOnly" type="success" @click="ops.pickUpload">
          <el-icon><Upload /></el-icon>
          上传
        </el-button>
        <el-button type="primary" @click="refreshFileList">
          <el-icon><Refresh /></el-icon>
          刷新
        </el-button>
      </div>

      <!-- 移动端工具栏 -->
      <div v-else class="toolbar-buttons-mobile" :style="pendingStyle">
        <el-button v-if="!ops.readOnly" type="primary" circle @click="ops.mkdir">
          <el-icon><FolderAdd /></el-icon>
        </el-button>
        <el-button v-if="!ops.readOnly" type="success" circle @click="ops.pickUpload">
          <el-icon><Upload /></el-icon>
        </el-button>
        <el-button type="primary" circle @click="refreshFileList">
          <el-icon><Refresh /></el-icon>
        </el-button>
      </div>
    </div>


    <LocalFileOps :ops="ops" />
    <!-- 文件列表 -->
    <!-- 加载遮罩盖整个列表区域（同网盘管理），转圈在页面中间而不是贴着表头 -->
    <div class="loading-host" v-loading="showLoading" :class="{ 'is-initial-loading': !firstLoaded }">
      <div
        class="file-list"
        @dragover.prevent="dragOver = true"
        @dragleave.prevent="dragOver = false"
        @drop.prevent="dragOver = false; ops.drop($event)"
        :class="{ 'has-mobile-batch-bar': isMobile && selectedFiles.length > 0, 'is-drag-over': dragOver }"
        ref="fileListRef"
        @scroll="handleScroll"
    >
      <!-- PC端表格视图 -->
      <el-table
          v-if="!isMobile"
          :data="rows"
          style="width: 100%"
          @row-click="handleRowClick"
          @selection-change="handleSelectionChange"
          @sort-change="handleSortChange"
          :default-sort="{ prop: 'name', order: 'ascending' }"
          :row-class-name="getRowClassName"
      >
        <el-table-column type="selection" width="55" :selectable="(row: FileEntry) => row.id !== UP_ID" />
        <el-table-column label="文件名" min-width="400" prop="name" sortable="custom">
          <template #default="{ row }">
            <div class="file-name">
              <el-icon :size="20" class="file-icon">
                <Back v-if="row.id === UP_ID"/>
                <Folder v-else-if="row.entryType === 'directory'"/>
                <Document v-else/>
              </el-icon>
              <span>{{ row.id === UP_ID ? '上一级' : row.name }}</span>
            </div>
          </template>
        </el-table-column>

        <el-table-column label="大小" width="120" prop="size" sortable="custom">
          <template #default="{ row }">
            <span v-if="row.entryType === 'file'">{{ formatFileSize(row.size) }}</span>
            <span v-else-if="row.id !== UP_ID" class="dir-size" @click.stop="calcDirSize(row.path)">{{ dirSizeText(row.path) }}</span>
            <span v-else></span>
          </template>
        </el-table-column>

        <el-table-column label="修改时间" width="180" prop="updatedAt" sortable="custom">
          <template #default="{ row }">
            <span>{{ row.id === UP_ID ? '' : formatTime(row.updatedAt) }}</span>
          </template>
        </el-table-column>

        <el-table-column label="操作" :width="actionColumnWidth" fixed="right" align="right" header-align="center">
          <template #default="{ row }">
            <div v-if="row.id !== UP_ID" class="row-actions">
              <el-button v-if="previewKind(row)" type="info" size="small" @click.stop="ops.run('preview', row)">预览</el-button>
              <el-button
                  v-if="row.entryType === 'file' && isArchiveName(row.name)"
                  :type="ops.extracting[row.path] ? 'warning' : 'primary'"
                  size="small"
                  plain
                  @click.stop="ops.run('extract', row)"
              >{{ ops.extractLabel(row) }}</el-button>
              <el-button
                  v-if="row.entryType === 'file' && isPkgName(row.name)"
                  type="success"
                  size="small"
                  :loading="ops.installing === row.path"
                  @click.stop="ops.run('install', row)"
              >安装</el-button>
              <el-button v-if="row.entryType === 'file'" type="primary" size="small" @click.stop="ops.download(row.path)">下载</el-button>
              <el-button v-if="ops.canModify(row)" type="danger" size="small" @click.stop="ops.confirmDelete([row])">删除</el-button>
              <el-dropdown trigger="click" @command="(cmd: string) => ops.run(cmd, row)">
                <el-button size="small" @click.stop>更多<el-icon class="el-icon--right"><ArrowDown /></el-icon></el-button>
                <template #dropdown>
                  <el-dropdown-menu>
                    <el-dropdown-item v-if="ops.canModify(row)" command="rename">重命名</el-dropdown-item>
                    <el-dropdown-item v-if="ops.canModify(row)" command="cut">剪切</el-dropdown-item>
                    <el-dropdown-item command="copy">复制</el-dropdown-item>
                    <el-dropdown-item command="zip">压缩</el-dropdown-item>
                    <el-dropdown-item command="props" divided>属性与权限</el-dropdown-item>
                    <el-dropdown-item v-if="row.entryType === 'file'" command="md5">MD5 校验</el-dropdown-item>
                    <el-dropdown-item v-if="row.entryType === 'file'" command="crc32">CRC32 校验</el-dropdown-item>
                  </el-dropdown-menu>
                </template>
              </el-dropdown>
            </div>
          </template>
        </el-table-column>
      </el-table>

      <!-- 移动端卡片视图 -->
      <div v-else class="mobile-file-list">
        <div v-if="parentPath" class="mobile-up-row" @click="navigateToDir(parentPath)">
          <el-icon :size="16"><Back /></el-icon>
          <span>上一级</span>
          <span class="mobile-up-row__path">{{ parentPath }}</span>
        </div>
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
                <span v-else class="dir-size" @click.stop="calcDirSize(item.path)">文件夹 · {{ dirSizeText(item.path) }}</span>
                <!-- 时间靠右：大小长短不一时，时间也对得齐 -->
                <span class="file-card-time">{{ formatTime(item.updatedAt) }}</span>
              </div>
            </div>
            <span v-if="ops.extracting[item.path]" class="card-progress">{{ ops.extractLabel(item) }}</span>
            <el-dropdown trigger="click" @command="(cmd: string) => ops.run(cmd, item)" @click.stop>
              <el-button text circle @click.stop><el-icon><MoreFilled /></el-icon></el-button>
              <template #dropdown>
                <el-dropdown-menu>
                  <el-dropdown-item v-for="m in ops.menuItems(item)" :key="m.key" :command="m.key" :divided="m.divided">{{ m.label }}</el-dropdown-item>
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
        <el-button size="small" @click="ops.setClipboard('move', selectedFiles)">剪切</el-button>
        <el-button size="small" @click="ops.setClipboard('copy', selectedFiles)">复制</el-button>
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
import { ref, reactive, computed, watch } from 'vue'
import { useRoute, useRouter } from 'vue-router'
import { ElMessage } from 'element-plus'
import {
  listLocalFiles, isArchiveName, isPkgName, withScope, listVolumes, statLocal,
  type Volume, type FileEntry, type SortField, type SortOrder,
} from '@/api/localFiles'
import { formatFileSize, formatTime } from '@/api/filesystem'
import LocalFileOps from '@/components/localFiles/LocalFileOps.vue'
import { useLocalFileOps, previewKind } from '@/composables/useLocalFileOps'
import { useInitialLoading } from '@/composables/useInitialLoading'
import { useIsMobile } from '@/utils/responsive'

const isMobile = useIsMobile()

const loading = ref(true) // 进页面就在加载，避免首帧闪「当前目录为空」
const loadingMore = ref(false)
const fileList = ref<FileEntry[]>([])
const currentPath = ref('')
// 首次加载（含浏览器刷新）转圈至少 300ms，转完表格再出来；之后加载遮罩延迟 300ms 才出现，
// 本地目录几十毫秒就读完，遮罩一闪而过反而像闪屏
const { ready: firstLoaded, showLoading } = useInitialLoading(() => loading.value, { delayMs: 300 })
const pendingStyle = computed(() => (currentPath.value ? undefined : { visibility: 'hidden' as const }))
const pathExpanded = ref(false)
watch(currentPath, () => { pathExpanded.value = false })
const rootPath = ref('')
const currentPage = ref(0)
const hasMore = ref(true)
// 排序状态（服务端排序：name/size/updated_at + 升降序）
const sortField = ref<SortField>('name')
const sortOrder = ref<SortOrder>('asc')
const fileListRef = ref<HTMLElement | null>(null)
const selectedFiles = ref<FileEntry[]>([])
const batchDeleting = ref(false)
const dragOver = ref(false)

// 本地路径的分隔符随系统而定：Windows 是 \，类 Unix 是 /，两种都要能拆
const PATH_SEPARATOR_RE = /[\\/]/

// ===== 下载目录 / 系统目录（整个文件系统），各自记住上次的位置 =====
type Mode = 'downloads' | 'all'
const route = useRoute()
const router = useRouter()
// 地址栏 ?mode=&dir= 优先（刷新页面原样恢复），没有再用上次记住的
const urlMode = route.query.mode === 'all' || route.query.mode === 'downloads' ? route.query.mode : null
const mode = ref<Mode>(urlMode ?? (localStorage.getItem('localFiles.mode') === 'all' ? 'all' : 'downloads'))
// 本页的接口都按当前模式带范围（见 withScope）
const scoped = <T>(fn: () => T): T => withScope(mode.value === 'all', fn)
const savedPathKey = () => `localFiles.path.${mode.value}`

const parentPath = computed(() => {
  if (!currentPath.value || currentPath.value === rootPath.value) return ''
  const trimmed = currentPath.value.replace(/[\\/]+$/, '')
  const i = trimmed.search(/[\\/][^\\/]*$/)
  return i <= 0 ? rootPath.value : trimmed.slice(0, i)
})

// 文件操作（菜单命令、新建、上传、粘贴、任务列表、各个弹窗），和下载管理的「打开文件夹」共用
const ops = useLocalFileOps({
  dir: () => currentPath.value || rootPath.value,
  names: () => fileList.value.map(f => f.name),
  scopeAll: () => mode.value === 'all',
  onRefresh: () => refreshFileList(),
})

// 表格第一行的「..」：点它回上一级
const UP_ID = '__up__'
const rows = computed<FileEntry[]>(() =>
  parentPath.value
    ? [{ id: UP_ID, name: '..', path: parentPath.value, entryType: 'directory', size: 0, updatedAt: '' } as unknown as FileEntry, ...fileList.value]
    : fileList.value,
)

function syncDirToUrl(dir: string) {
  if (route.path !== '/local') return
  const query = { ...route.query, mode: mode.value, dir: dir === rootPath.value ? undefined : dir }
  if (route.query.mode === query.mode && route.query.dir === query.dir) return
  void router.replace({ query })
}

async function openSavedPath(fromUrl = false) {
  // 先读出要恢复的位置：加载根目录时会把根目录写回 localStorage 和地址栏，覆盖掉它
  const urlDir = fromUrl && typeof route.query.dir === 'string' ? route.query.dir : ''
  const saved = urlDir || localStorage.getItem(savedPathKey()) || ''
  // 第一帧就按记住的位置显示路径和按钮（根路径也用上次记下的），加载完内容不变，整页刷新不闪；
  // 再只取 1 条确认真实根路径，然后打开记住的位置；打不开才回根目录
  const rootKey = `localFiles.root.${mode.value}`
  loading.value = true // 这一步不显示列表，但要显示加载中，否则会闪一下「当前目录为空」
  if (!rootPath.value) rootPath.value = localStorage.getItem(rootKey) || ''
  if (saved) currentPath.value = saved
  try {
    rootPath.value = (await scoped(() => listLocalFiles('', 0, 1))).currentPath
    localStorage.setItem(rootKey, rootPath.value)
  } catch { /* 下面 loadFiles('') 会报错提示 */ }
  if (saved && await loadFiles(saved, false, true)) return
  currentPath.value = ''
  await loadFiles('')
}

// ===== 系统目录下的磁盘下拉 =====
const volumeMenuRef = ref<{ handleOpen: () => void }>()
const volumes = ref<Volume[]>([])
const volumesError = ref('')
function onAllModeClick() {
  if (mode.value !== 'all') return // 第一次点是切换模式，不弹
  volumeMenuRef.value?.handleOpen()
  volumesError.value = ''
  scoped(listVolumes)
    .then(v => { volumes.value = v; if (!v.length) volumesError.value = '没有找到磁盘' })
    .catch(() => { volumesError.value = '读取磁盘列表失败' })
}
function volumeName(path: string) {
  if (path === '/data') return '内置存储 /data'
  if (path.startsWith('/mnt/usb')) return `USB ${path}`
  return `扩展存储 ${path}`
}
function openVolume(path: string) {
  loadFiles(path)
}

function switchMode(m: Mode) {
  localStorage.setItem('localFiles.mode', m)
  rootPath.value = ''
  currentPath.value = ''
  fileList.value = []
  openSavedPath()
}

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

/** quiet：打开记住的位置失败（文件夹没了）时不提示，停在根目录 */
async function loadFiles(path: string, append: boolean = false, quiet = false): Promise<boolean> {
  if (append) {
    loadingMore.value = true
  } else {
    loading.value = true
    currentPage.value = 0
    hasMore.value = true
  }

  try {
    const page = append ? currentPage.value : 0
    const data = await scoped(() => listLocalFiles(path, page, 100, sortField.value, sortOrder.value))

    if (append) {
      fileList.value = [...fileList.value, ...data.entries]
    } else {
      // 换了目录：新列表出来后回到顶部；刷新当前目录保持位置
      const dirChanged = data.currentPath !== currentPath.value
      fileList.value = data.entries
      currentPath.value = data.currentPath
      if (dirChanged && fileListRef.value) fileListRef.value.scrollTop = 0
      if (!rootPath.value) {
        rootPath.value = data.currentPath
      }
      // 与桌面端 el-table 换数据后清空勾选一致（含切目录 / 刷新 / 排序）
      selectedFiles.value = []
      localStorage.setItem(savedPathKey(), data.currentPath)
      syncDirToUrl(data.currentPath)
    }

    hasMore.value = data.hasMore
    currentPage.value = data.page
    return true
  } catch (error: any) {
    if (!quiet) ElMessage.error(error.message || '加载本地文件列表失败')
    return false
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
  ops.confirmDelete(selectedFiles.value)
}

// 文件夹大小：点「计算」才统计（大文件夹要遍历很久），结果按路径记住，切目录回来还在
const dirSizes = reactive<Record<string, string>>({})
function dirSizeText(path: string): string {
  return dirSizes[path] ?? '计算'
}
async function calcDirSize(path: string) {
  if (dirSizes[path] && dirSizes[path] !== '失败') return
  dirSizes[path] = '计算中…'
  try {
    const info = await scoped(() => statLocal(path))
    // 文件太多时后端只统计一部分，显示成「≥ 大小」
    dirSizes[path] = `${info.partial ? '≥ ' : ''}${formatFileSize(info.size)}`
  } catch {
    dirSizes[path] = '失败'
  }
}

// 操作列宽度 = 当前列表里按钮最多那一行的实际宽度
// （小按钮 = 12px/字 + 左右内边距和边框 24px，按钮间距 8px，单元格内边距 24px，再留 16px 余量）
// 操作列宽度按当前目录里按钮最多的一行算（只有文件夹时窄一些，不留大片空白）。
// 防抖：加载中 / 列表为空时沿用上次的宽度，点刷新按钮时表头不动
function actionLabels(row: FileEntry): string[] {
  const labels: string[] = []
  if (row.entryType === 'file') labels.push('下载')
  if (previewKind(row)) labels.push('预览')
  if (row.entryType === 'file' && isArchiveName(row.name)) labels.push('解压中')
  if (row.entryType === 'file' && isPkgName(row.name)) labels.push('安装')
  labels.push('删除', '更多  ')
  return labels
}
const actionColumnWidth = ref(160)
watch(fileList, rows => {
  if (rows.length === 0) return
  const widest = Math.max(...rows.map(row => {
    const labels = actionLabels(row)
    return labels.reduce((w, l) => w + l.length * 12 + 24, 0) + (labels.length - 1) * 8
  }))
  actionColumnWidth.value = Math.max(widest + 40, 80)
})

// 在 setup 里直接调用（不放 onMounted）：它同步部分会先填好记住的路径，第一次渲染就是最终的路径和按钮。
// 放 onMounted 的话第一帧按空路径渲染（按钮隐藏），挂载后再显示，「刷新」按钮的过渡会让它闪一帧
openSavedPath(true)
</script>

<script lang="ts">
export { Folder, FolderOpened, Document, Refresh, Loading, Delete, Upload, MoreFilled, Back, FolderAdd, Scissor, CopyDocument, ArrowDown } from '@element-plus/icons-vue'
</script>

<style scoped lang="scss">
.nav-left {
  display: flex;
  align-items: center;
  gap: 10px;
  min-width: 0;
  flex: 1 1 320px;
  overflow: hidden;
  /* Element Plus 的单选按钮用 outline 画边框，画在盒子外 1px；不留这 1px 会被上面的 hidden 裁掉 */
  padding: 1px;

  :deep(.el-breadcrumb) {
    min-width: 0;
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }

  :deep(.el-breadcrumb__item) {
    float: none;
    display: inline-flex;
    align-items: center;
  }

  .crumb-link {
    white-space: nowrap;
  }
}

.mode-switch {
  flex-shrink: 0;
}

.dir-size {
  color: var(--el-color-primary);
  cursor: pointer;
}

/* 和旁边的按钮一样高、一样大的字 */
.readonly-tag {
  margin-right: 4px;
  height: 28px;
  font-size: 13px;
}

.up-hint {
  margin-left: 8px;
}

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

// 虚线框画在不滚动的外层上并压在最上面：outline 画在列表自身会被吸顶表头盖住
.loading-host:has(> .file-list.is-drag-over)::after {
  content: '';
  position: absolute;
  inset: 4px;
  border: 2px dashed var(--el-color-primary);
  pointer-events: none;
  z-index: 10;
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
  flex-wrap: wrap; // 窄屏时按钮换到下一行，面包屑不被挤成竖排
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

  // 样式同选择目录弹窗里的路径（FilePicker/NavigatorBar），只是没有输入框边框
  .crumb-folder {
    flex-shrink: 0;
    margin-right: -4px;
    color: var(--el-text-color-secondary);
  }

  :deep(.el-breadcrumb) {
    font-size: 14px;
  }

  // 点击热区放在层级文字上，分隔符不参与点击
  .crumb-link {
    display: inline-flex;
    align-items: center;
    padding: 2px 4px;
    border-radius: 4px;
    color: var(--el-text-color-regular);
    font-weight: normal;
  }

  :deep(.el-breadcrumb__item.is-last) .crumb-link {
    color: var(--el-text-color-primary);
    font-weight: 500;
  }

  // 非当前层级的路径可点击跳转，给出手型指针与悬停高亮
  :deep(.el-breadcrumb__item:not(.is-last)) .crumb-link {
    cursor: pointer;

    &:hover {
      color: var(--el-color-primary);
      background-color: var(--el-fill-color-light);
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
  padding: 4px 20px 20px; // 表头紧贴工具栏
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
}

// 悬停时整行变色，包括右侧固定的操作列（它有自己的底色，不跟着行走）
:deep(.el-table__body tr:hover > td.el-table__cell),
:deep(.el-table__body tr.hover-row > td.el-table__cell) {
  background-color: var(--el-table-row-hover-bg-color) !important;
}

// 去掉单元格背景的渐变：固定列和普通列是分开绘制的，渐变途中被重绘打断时
// 普通列会停在悬停色上（移开后残留半行高亮）
:deep(.el-table__body td.el-table__cell) {
  transition: none;
}

:deep(.el-table__row) {
  &:hover .file-name {
    color: #409eff;
  }
}

.is-mobile {
  // 第一行：「下载目录 / 系统目录」居中；第二行：路径（一行、超出省略）+ 右侧按钮。
  // nav-left 用 display: contents，让切换、图标、路径直接和按钮排在同一个弹性容器里
  .breadcrumb-bar {
    column-gap: 8px;
    row-gap: 10px;
  }

  .nav-left {
    display: contents;
  }

  .mode-switch {
    flex: 0 0 100%;
    justify-content: center;
  }

  .crumb-folder {
    margin-right: 0;
  }

  .nav-left :deep(.el-breadcrumb) {
    flex: 1 1 0;
    display: flex;
    align-items: center;
  }

  .nav-left :deep(.el-breadcrumb__item) {
    min-width: 0;
  }

  .nav-left :deep(.el-breadcrumb__item:first-child) {
    flex-shrink: 0;
  }

  .nav-left :deep(.el-breadcrumb__inner) {
    display: block;
    min-width: 0;
    overflow: hidden;
  }

  .nav-left :deep(.el-breadcrumb__item .crumb-link) {
    display: block;
    overflow: hidden;
    text-overflow: ellipsis;
  }

  // 收起时只显示「根目录 / … / 当前文件夹」：中间几级藏起来，第一级的分隔符后面补一个「… /」
  .nav-left .el-breadcrumb:not(.path-expanded) {
    :deep(.el-breadcrumb__item:not(:first-child):not(.is-last)) {
      display: none;
    }

    :deep(.el-breadcrumb__item:first-child:has(~ .el-breadcrumb__item:not(.is-last)) .el-breadcrumb__separator::after) {
      content: '…\00a0\00a0\00a0/'; // 不换行空格，和其他分隔符一样宽
      margin-left: 9px;
    }
  }

  // 点当前这一级：路径占满整行、正常折行显示全部，按钮挪到下一行
  .nav-left :deep(.el-breadcrumb.path-expanded) {
    flex: 1 1 calc(100% - 28px); // 留出前面文件夹图标的位置
    flex-wrap: wrap;
    row-gap: 4px;

    .el-breadcrumb__item {
      flex-shrink: 0;
      max-width: 100%;
    }

    .crumb-link {
      white-space: normal;
      word-break: break-all;
      line-height: 1.5;
    }
  }

  .toolbar-buttons-mobile {
    margin-left: auto;

    // 圆按钮之间只用 gap（同网盘管理）
    .el-button + .el-button {
      margin-left: 0;
    }
  }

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

// 手机端「上一级」：比文件夹卡片矮的一条，同样的浅蓝灰底
.mobile-up-row {
  display: flex;
  align-items: center;
  gap: 6px;
  padding: 10px 12px;
  border-radius: 12px;
  background: #f4f7fc; // 同文件夹卡片的底色
  color: var(--el-color-primary);
  font-size: 14px;
  cursor: pointer;

  &:active {
    background: #e8eef8;
  }

  &__path {
    flex: 1;
    min-width: 0;
    overflow: hidden;
    white-space: nowrap;
    text-overflow: ellipsis;
    color: var(--el-text-color-secondary);
    font-size: 12px;
  }
}

// 按下反馈只在点卡片本身时出现：点卡片里的按钮 / 勾选框时卡片底色不变
.mobile-file-card {
  display: flex;
  align-items: center;
  justify-content: space-between;
  padding: 12px 12px 12px 10px;
  background: #f9f9f9;
  border-radius: 12px;
  cursor: pointer;
  transition: all 0.2s;

  &:active:not(:has(.el-button:active, .el-checkbox:active, .el-dropdown:active)) {
    background: #f0f0f0;
  }

  &.is-folder {
    background: #f4f7fc; // 文件夹：很浅的蓝灰，和文件的浅灰稍有区别

    &:active:not(:has(.el-button:active, .el-checkbox:active, .el-dropdown:active)) {
      background: #e8eef8;
    }
  }

  &.is-selected {
    background: var(--el-color-primary-light-9);

    &:active:not(:has(.el-button:active, .el-checkbox:active, .el-dropdown:active)) {
      background: var(--el-color-primary-light-8);
    }

    &.is-folder {
      background: var(--el-color-primary-light-9);

      &:active:not(:has(.el-button:active, .el-checkbox:active, .el-dropdown:active)) {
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

  .file-card-time {
    margin-left: auto;
    padding-left: 8px;
    flex-shrink: 0;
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

/* 系统目录按钮外面包了一层下拉：边框 / 圆角按「组里最后一个按钮」来 */
.mode-switch .volume-dropdown :deep(.el-radio-button .el-radio-button__inner) {
  border-left: 0;
  border-radius: 0 var(--el-border-radius-base) var(--el-border-radius-base) 0;
}

.volume-dropdown :deep(.el-radio-button.is-active .el-radio-button__inner) {
  box-shadow: -1px 0 0 0 var(--el-color-primary);
}

.volume-arrow {
  margin-left: 4px;
  font-size: 12px;
  vertical-align: -1px;
}

/* 下拉菜单挂在 body 上，组件内的 scoped 样式够不着，用 :global */
:global(.volume-menu .volume-path) {
  margin-right: 16px;
}

:global(.volume-menu .volume-free) {
  margin-left: auto;
  font-size: 12px;
  color: var(--el-text-color-secondary);
}

/* 手机上一行放不下：盘名一行，容量另起一行，不超出屏幕 */
@media (max-width: 767px) {
  :global(.volume-menu .volume-item) {
    flex-direction: column;
    align-items: flex-start;
    padding-top: 6px;
    padding-bottom: 6px;
    line-height: 1.5;
  }

  :global(.volume-menu .volume-path),
  :global(.volume-menu .volume-free) {
    margin: 0;
  }
}
</style>
