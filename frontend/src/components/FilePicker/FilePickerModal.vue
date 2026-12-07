<template>
  <!-- 手机上从底部弹出（同分享弹窗），电脑上居中对话框 -->
  <component
      :is="isMobile ? ElDrawer : ElDialog"
      v-model="visible"
      :title="title"
      v-bind="isMobile ? { direction: 'btt', size: '90%', class: 'is-mobile file-picker-drawer' } : { width: '800px' }"
      :close-on-click-modal="false"
      @open="handleOpen"
      @close="handleClose"
  >
    <!-- 导航栏 -->
    <NavigatorBar
        :current-path="store.currentPath"
        :can-go-back="store.canGoBack"
        :can-go-forward="store.canGoForward"
        :can-go-up="!store.isRoot"
        :mode="mode"
        @navigate="handleNavigate"
        @back="store.goBack"
        @forward="store.goForward"
        @up="store.goToParent"
        @refresh="store.refresh"
        @search="handleSearchFiles"
        @clear-search="store.clearSearch"
    />

    <!-- 只浏览模式：剪贴板条、任务列表（有内容才出现）和操作弹窗 -->
    <div v-if="ops" class="browse-ops">
      <LocalFileOps :ops="ops" />
    </div>

    <!-- 内容区 -->
    <div class="loading-host loading-host--block" v-loading="store.loading">
      <div
        class="content-area"
        ref="contentAreaRef"
        @contextmenu="onBlankMenu"
        @dragover="onDragOver"
        @drop="onDrop"
    >
      <ErrorState
          v-if="store.error"
          :message="store.error"
          @retry="store.refresh"
      />
      <EmptyState
          v-else-if="!store.loading && store.entries.length === 0"
      />
      <FileList
          v-else
          :entries="store.entries"
          :selection="store.selection"
          :multi-selection="store.multiSelection"
          :select-type="effectiveSelectType"
          :multiple="isMultiSelectMode"
          :item-menu="!!ops && isMobile"
          @select="handleSelect"
          @item-menu="onItemMenu"
          @open="handleOpen2"
          @toggle-select="handleToggleSelect"
          @select-all="handleSelectAll"
          @clear-selection="handleClearSelection"
      />
    </div>
    </div>

    <!-- 分页加载更多 -->
    <div v-if="store.hasMore" class="load-more">
      <el-button
          text
          :loading="store.loading"
          @click="store.loadMore"
      >
        加载更多 ({{ store.entries.length }}/{{ store.total }})
      </el-button>
    </div>

    <!-- 下载到哪：属于内容，不放底部；右边是「设为默认」 -->
    <div v-if="mode === 'download'" class="download-target">
        <!-- 可写状态直接跟在路径右边；uid:gid 对用户没意义，只放在悬停提示里备查 -->
        <div class="download-path">
          <span class="label">下载到:</span>
          <span class="path" :title="currentDownloadPath">{{ currentDownloadPath || '请选择目录' }}</span>
          <el-tag
              v-if="store.permissionInfo"
              :type="store.permissionInfo.canWrite ? 'success' : 'danger'"
              size="small"
              class="perm-tag"
              :title="`目录所属 ${store.permissionInfo.dirOwner}:${store.permissionInfo.dirGroup}，程序用户 ${store.permissionInfo.processUser}:${store.permissionInfo.processGroup}`"
          >
            {{ store.permissionInfo.canWrite ? '可写入' : '无写权限，下载可能失败' }}
          </el-tag>
        </div>
      <el-checkbox v-model="setAsDefault" class="set-default-checkbox">
        设为默认下载目录
      </el-checkbox>
    </div>

    <!-- 底部操作栏 -->
    <template #footer>
      <div class="footer-bar">
        <!-- 上传模式 -->
        <template v-if="mode === 'upload'">
          <div class="upload-info">
            <span class="selected-info">
              <template v-if="isMultiSelectMode && store.multiSelection.length > 0">
                已选择: {{ store.multiSelection.length }} 个文件/文件夹
              </template>
              <template v-else-if="store.selection">
                已选择: {{ store.selection.name }}
              </template>
              <template v-else>
                未选择
              </template>
            </span>
            <div class="upload-options">
              <div v-if="showEncryption" class="encrypt-switch">
                <el-icon><Lock /></el-icon>
                <span>加密上传</span>
                <el-switch v-model="encryptEnabled" size="small" />
              </div>
              <div v-if="showSkipRapid" class="skip-rapid-switch" title="不计算本地 MD5、不尝试秒传，直接分片上传（同 BaiduPCS-Go --norapid）。适合确定网盘里没有的新文件，可省去整文件读取一遍的时间">
                <span>跳过秒传</span>
                <el-switch v-model="skipRapidUpload" size="small" />
              </div>
              <div v-if="showConflictStrategy" class="conflict-strategy-inline">
                <span class="label">冲突策略:</span>
                <el-select
                    v-model="uploadConflictStrategy"
                    placeholder="选择策略"
                    style="width: 140px"
                >
                  <el-option label="智能去重" value="smart_dedup" />
                  <el-option label="自动重命名" value="auto_rename" />
                  <el-option label="覆盖" value="overwrite" />
                </el-select>
              </div>
            </div>
          </div>
          <div class="actions">
            <el-button @click="handleClose">取消</el-button>
            <el-button
                type="primary"
                :disabled="!canConfirmUpload"
                @click="handleConfirm"
            >
              {{ confirmText }}{{ isMultiSelectMode && store.multiSelection.length > 1 ? ` (${store.multiSelection.length})` : '' }}
            </el-button>
          </div>
        </template>

        <!-- 只浏览（下载管理的「打开文件夹」） -->
        <template v-else-if="mode === 'browse'">
          <div class="download-info" />
          <div class="actions">
            <!-- 手机上没有右键：这里打开当前文件夹的菜单（新建、上传、粘贴、刷新） -->
            <el-button v-if="ops && isMobile" @click="onBlankMenu">文件夹操作</el-button>
            <el-button @click="handleClose">关闭</el-button>
          </div>
        </template>

        <!-- 纯目录选择模式 -->
        <template v-else-if="mode === 'select-directory'">
          <div class="download-info">
            <div class="download-path">
              <span class="label">已选择:</span>
              <span class="path" :title="currentDownloadPath">{{ currentDownloadPath || '请选择目录' }}</span>
            </div>
          </div>
          <div class="actions">
            <el-button @click="handleClose">取消</el-button>
            <el-button
                type="primary"
                :disabled="!canConfirm"
                @click="handleConfirm"
            >
              {{ confirmText }}
            </el-button>
          </div>
        </template>

        <!-- 下载模式 -->
        <template v-else>
          <div class="download-info">
            <div v-if="showConflictStrategy" class="download-options">
              <div v-if="showConflictStrategy" class="conflict-strategy-inline">
                <span class="label">冲突策略:</span>
                <el-select
                    v-model="conflictStrategy"
                    placeholder="选择策略"
                    style="width: 140px"
                >
                  <el-option label="覆盖" value="overwrite" />
                  <el-option label="跳过" value="skip" />
                  <el-option label="自动重命名" value="auto_rename" />
                </el-select>
              </div>
            </div>
          </div>
          <div class="actions">
            <el-button @click="handleClose">取消</el-button>
            <el-button
                v-if="showUseDefaultButton"
                @click="handleUseDefault"
            >
              默认路径下载
            </el-button>
            <el-button
                type="primary"
                :disabled="!canConfirm"
                @click="handleConfirm"
            >
              下载
            </el-button>
          </div>
        </template>
      </div>
    </template>

    <FileContextMenu
        v-if="ops"
        v-model="menu.visible"
        :x="menu.x"
        :y="menu.y"
        :items="menuItems"
        @select="onMenuSelect"
    />
  </component>
</template>

<script setup lang="ts">
import { computed, watch, ref, reactive, provide } from 'vue'
import { ElDialog, ElDrawer } from 'element-plus'
import { useFilePickerStore } from '@/stores/filepicker'
import { useIsMobile } from '@/utils/responsive'
import type { FileEntry } from '@/api/filesystem'
import NavigatorBar from './NavigatorBar.vue'
import FileList from './FileList.vue'
import EmptyState from './EmptyState.vue'
import ErrorState from './ErrorState.vue'
import FileContextMenu, { type ContextMenuItem } from '@/components/FileContextMenu.vue'
import LocalFileOps from '@/components/localFiles/LocalFileOps.vue'
import { useLocalFileOps } from '@/composables/useLocalFileOps'
import { Lock } from '@element-plus/icons-vue'

// 响应式检测
const isMobile = useIsMobile()

const props = withDefaults(defineProps<{
  modelValue: boolean
  selectType?: 'file' | 'directory' | 'both'
  title?: string
  confirmText?: string
  mode?: 'upload' | 'download' | 'select-directory' | 'browse'  // browse：只浏览，不选择
  initialPath?: string
  defaultDownloadDir?: string
  multiple?: boolean  // 是否支持多选（上传模式默认 true）
  showEncryption?: boolean  // 是否显示加密选项（上传模式）
  showConflictStrategy?: boolean  // 是否显示冲突策略选择
  defaultConflictStrategy?: string  // 默认冲突策略
  defaultUploadConflictStrategy?: string  // 默认上传冲突策略
  showSkipRapid?: boolean  // 是否显示"跳过秒传"开关（上传模式）
  defaultSkipRapidUpload?: boolean  // "跳过秒传"默认值（来自设置）
}>(), {
  selectType: 'both',
  title: '选择文件',
  confirmText: '确定',
  mode: 'upload',
  multiple: true,
  showEncryption: false,
  showConflictStrategy: false,
  defaultConflictStrategy: 'overwrite',
  defaultUploadConflictStrategy: 'smart_dedup',
  showSkipRapid: false,
  defaultSkipRapidUpload: false,
})

const emit = defineEmits<{
  'update:modelValue': [value: boolean]
  'select': [entry: FileEntry, encrypt: boolean, conflictStrategy?: string, skipRapidUpload?: boolean]
  'select-multiple': [entries: FileEntry[], encrypt: boolean, conflictStrategy?: string, skipRapidUpload?: boolean]  // 多选确认事件
  'confirm-download': [payload: { path: string, setAsDefault: boolean, conflictStrategy?: string }]
  'confirm': [path: string]  // 纯目录选择模式
  'use-default': [conflictStrategy?: string]
}>()

const store = useFilePickerStore()

// 进了别的文件夹：新列表出来后回到顶部（store 在请求成功后才改 currentPath，加载中不会先跳）
const contentAreaRef = ref<HTMLElement | null>(null)
watch(() => store.currentPath, () => {
  const area = contentAreaRef.value
  if (!area) return
  area.scrollTop = 0
  const inner = area.querySelector<HTMLElement>('.file-list')
  if (inner) inner.scrollTop = 0
}, { flush: 'post' })

// ===== 只浏览模式（下载管理的「打开文件夹」）：右键菜单做本地文件页的大部分操作 =====
// 这里浏览的是整个文件系统的绝对路径，所以接口固定用系统目录范围（只有 /data、/user、外接盘里能改）
provide('inFilePicker', true)
const ops = props.mode === 'browse'
  ? useLocalFileOps({
      dir: () => store.currentPath,
      names: () => store.entries.map(e => e.name),
      scopeAll: true,
      onRefresh: () => store.refresh(),
    })
  : null

// entry 为空 = 在空白处右键，菜单是当前文件夹的操作
const menu = reactive({ visible: false, x: 0, y: 0, entry: null as FileEntry | null })
const menuItems = computed<ContextMenuItem[]>(() => {
  if (!ops) return []
  if (menu.entry) return ops.menuItems(menu.entry)
  const items: ContextMenuItem[] = ops.readOnly ? [] : [{ key: 'mkdir', label: '新建文件夹' }, { key: 'upload', label: '上传' }]
  if (ops.clipboard) items.push({ key: 'paste', label: '粘贴', disabled: ops.readOnly, disabledReason: '这里只读' })
  items.push({ key: 'refresh', label: '刷新', divided: items.length > 0 })
  return items
})

function openMenu(e: MouseEvent, entry: FileEntry | null) {
  e.preventDefault()
  e.stopPropagation() // 条目上的右键不再冒泡成空白处的
  Object.assign(menu, { visible: true, x: e.clientX, y: e.clientY, entry })
  if (entry) store.selectEntry(entry)
}

function onItemMenu(entry: FileEntry, e: MouseEvent) {
  if (ops) openMenu(e, entry)
}

function onBlankMenu(e: MouseEvent) {
  if (ops) openMenu(e, null)
}

function onMenuSelect(key: string) {
  if (!ops) return
  if (menu.entry) ops.run(key, menu.entry)
  else if (key === 'mkdir') ops.mkdir()
  else if (key === 'upload') ops.pickUpload()
  else if (key === 'paste') ops.paste()
  else if (key === 'refresh') store.refresh()
}

// 拖文件进列表 = 上传到当前文件夹（只浏览模式）
function onDragOver(e: DragEvent) {
  if (ops) e.preventDefault()
}

function onDrop(e: DragEvent) {
  if (!ops) return
  e.preventDefault()
  ops.drop(e)
}

// 下载模式状态
const setAsDefault = ref(false)
const conflictStrategy = ref(props.defaultConflictStrategy)

// 上传模式状态
const encryptEnabled = ref(false)
const uploadConflictStrategy = ref(props.defaultUploadConflictStrategy)
const skipRapidUpload = ref(props.defaultSkipRapidUpload)

// 是否启用多选模式（上传模式 + multiple 为 true）
const isMultiSelectMode = computed(() => {
  return props.mode === 'upload' && props.multiple
})

// 是否为目录选择模式（下载或纯目录选择）
const isDirectoryMode = computed(() => {
  return props.mode === 'download' || props.mode === 'select-directory'
})

// 下载模式下实际使用的 selectType（强制为 directory）
const effectiveSelectType = computed(() => {
  return isDirectoryMode.value ? 'directory' : props.selectType
})

// 下载模式下的当前选中路径（用于底部显示）
const currentDownloadPath = computed(() => {
  // 优先使用选中的目录
  if (store.selection && store.selection.entryType === 'directory') {
    return store.selection.path
  }
  // 否则使用当前浏览的目录
  return store.currentPath
})

// 是否显示默认路径下载按钮
const showUseDefaultButton = computed(() => {
  return props.mode === 'download' && props.defaultDownloadDir
})

// 对话框可见性
const visible = computed({
  get: () => props.modelValue,
  set: (val) => emit('update:modelValue', val),
})

// 是否可确认（下载/目录选择模式）
const canConfirm = computed(() => {
  if (isDirectoryMode.value) {
    // 目录选择模式：只要有当前路径就可以确认
    return !!currentDownloadPath.value
  }
  return false
})

// 是否可确认上传（上传模式）
const canConfirmUpload = computed(() => {
  if (isMultiSelectMode.value) {
    // 多选模式：有选中的文件/文件夹
    return store.multiSelection.length > 0
  }

  // 单选模式：原有逻辑
  if (!store.selection) return false

  if (props.selectType === 'file' && store.selection.entryType !== 'file') {
    return false
  }
  if (props.selectType === 'directory' && store.selection.entryType !== 'directory') {
    return false
  }

  return true
})

// 对话框打开
function handleOpen() {
  store.reset()
  setAsDefault.value = false
  encryptEnabled.value = false
  conflictStrategy.value = props.defaultConflictStrategy
  uploadConflictStrategy.value = props.defaultUploadConflictStrategy
  skipRapidUpload.value = props.defaultSkipRapidUpload

  // 根据模式确定初始路径
  if (props.mode === 'download') {
    // 下载模式：优先使用 initialPath，其次 defaultDownloadDir
    const initialPath = props.initialPath || props.defaultDownloadDir || ''
    if (initialPath) {
      store.jumpToPath(initialPath)
    } else {
      store.loadDirectory('')
    }
  } else {
    // 上传模式：使用 initialPath 或空路径
    if (props.initialPath) {
      store.jumpToPath(props.initialPath)
    } else {
      // 先加载根目录列表，再检查是否有 defaultPath 可以直接进入
      store.loadDirectory('').then(() => {
        if (store.serverDefaultPath) {
          store.navigateTo(store.serverDefaultPath)
        }
      })
    }
  }
}

// 对话框关闭
function handleClose() {
  visible.value = false
}

// 导航到路径
function handleNavigate(path: string) {
  // 空路径（Windows 的"计算机"根目录）直接使用 navigateTo，会调用 getRoots() 获取驱动器列表
  // 避免调用 gotoPath 接口导致路径解析问题
  if (!path) {
    store.navigateTo('')
  } else {
    store.jumpToPath(path)
  }
}

// 搜索文件
function handleSearchFiles(keyword: string) {
  store.search(keyword)
}

// 选择条目（单击）
function handleSelect(entry: FileEntry) {
  // 单击总是选中条目（用于视觉反馈）
  // 只是在确认时检查类型是否匹配
  store.selectEntry(entry)
}

// 双击打开
function handleOpen2(entry: FileEntry) {
  if (entry.entryType === 'directory') {
    // 双击目录 → 进入目录
    store.openEntry(entry)
  } else if (props.selectType !== 'directory') {
    // 双击文件 → 选中并确认（如果允许选择文件）
    store.selectEntry(entry)
    handleConfirm()
  }
}

// 确认选择
function handleConfirm() {
  if (props.mode === 'download') {
    // 下载模式：发射 confirm-download 事件
    const downloadPath = currentDownloadPath.value
    if (downloadPath) {
      emit('confirm-download', {
        path: downloadPath,
        setAsDefault: setAsDefault.value,
        conflictStrategy: props.showConflictStrategy ? conflictStrategy.value : undefined
      })
      visible.value = false
    }
  } else if (props.mode === 'select-directory') {
    // 纯目录选择模式：发射 confirm 事件
    const selectedPath = currentDownloadPath.value
    if (selectedPath) {
      emit('confirm', selectedPath)
      visible.value = false
    }
  } else {
    // 上传模式
    if (isMultiSelectMode.value && store.multiSelection.length > 0) {
      // 多选模式：发射 select-multiple 事件
      emit('select-multiple',
          [...store.multiSelection],
          encryptEnabled.value,
          props.showConflictStrategy ? uploadConflictStrategy.value : undefined,
          props.showSkipRapid ? skipRapidUpload.value : undefined
      )
      visible.value = false
    } else if (store.selection && canConfirmUpload.value) {
      // 单选模式：原有逻辑
      emit('select',
          store.selection,
          encryptEnabled.value,
          props.showConflictStrategy ? uploadConflictStrategy.value : undefined,
          props.showSkipRapid ? skipRapidUpload.value : undefined
      )
      visible.value = false
    }
  }
}

// 使用默认路径下载
function handleUseDefault() {
  emit('use-default', props.showConflictStrategy ? conflictStrategy.value : undefined)
  visible.value = false
}

// 多选：切换选中
function handleToggleSelect(entry: FileEntry) {
  store.toggleMultiSelect(entry)
}

// 多选：全选
function handleSelectAll() {
  store.selectAll(effectiveSelectType.value)
}

// 多选：清除选择
function handleClearSelection() {
  store.clearMultiSelection()
}

// 监听 selectType 变化，清除不合适的选择
watch(() => props.selectType, () => {
  if (store.selection) {
    if (props.selectType === 'file' && store.selection.entryType !== 'file') {
      store.selectEntry(null)
    }
    if (props.selectType === 'directory' && store.selection.entryType !== 'directory') {
      store.selectEntry(null)
    }
  }
})
</script>

<style scoped>
.content-area {
  height: 320px;
  overflow-y: auto;
  border: 1px solid var(--el-border-color);
  border-radius: 4px;
  margin: 12px 0 12px; /* 和下面「下载到」那块拉开一点 */
}

/* 手机抽屉里：文件列表占满剩下的高度（抽屉 90% 高，减去导航栏和底部信息） */
.is-mobile .content-area {
  flex: 1;
  height: auto;
  min-height: 120px;
  margin-top: 8px;
}

/* 剪贴板条、任务列表放在弹窗里：去掉页面用的左右留白，任务列表加个框 */
.browse-ops :deep(.clipboard-bar) {
  margin: 8px 0 0;
}

.browse-ops :deep(.task-panel) {
  margin-top: 8px;
  border: 1px solid var(--el-border-color);
  border-radius: 4px;
}

.browse-ops :deep(.task-panel__head),
.browse-ops :deep(.upload-list) {
  padding-left: 12px;
  padding-right: 12px;
}

.load-more {
  text-align: center;
  padding: 8px;
}

.footer-bar {
  display: flex;
  justify-content: space-between;
  align-items: flex-end; /* 左边信息多行时，按钮贴底部右侧 */
  width: 100%;
}

/* 上传模式信息区 */
.upload-info {
  display: flex;
  flex-direction: column;
  gap: 8px;
  max-width: 450px;
}

.selected-info {
  color: var(--el-text-color-secondary);
  font-size: 14px;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
  max-width: 400px;
}

.upload-options {
  display: flex;
  flex-direction: column;
  gap: 8px;
}

.encrypt-switch,
.skip-rapid-switch {
  display: flex;
  align-items: center;
  gap: 6px;
  font-size: 13px;
  color: var(--el-text-color-regular);
}

.actions {
  display: flex;
  flex-wrap: wrap;
  justify-content: flex-end;
  gap: 8px;
}

/* 下载模式样式 */
.download-info {
  display: flex;
  flex-direction: column;
  gap: 8px;
  flex: 1;
  min-width: 0;
  margin-right: 16px;
}

.download-path {
  display: flex;
  align-items: center;
  gap: 8px;
  font-size: 14px;
}

.download-path .label {
  color: var(--el-text-color-secondary);
  flex-shrink: 0;
}

.download-path .path {
  color: var(--el-text-color-primary);
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.download-options {
  display: flex;
  flex-direction: column;
  gap: 8px;
}

.download-target {
  display: flex;
  align-items: center;
  gap: 16px;
  margin-bottom: 18px; /* 内容到底部按钮约 34px，和分享弹窗一样 */
}

.download-target .download-path {
  flex: 1;
  min-width: 0;
}

.set-default-checkbox {
  flex-shrink: 0;
  height: auto;
  margin: 0;
}

/* 和右边按钮一样高（32px）、一样大的字 */
.conflict-strategy-inline {
  display: flex;
  align-items: center;
  gap: 8px;
  font-size: 14px;
}

.conflict-strategy-inline .label {
  color: var(--el-text-color-secondary);
  flex-shrink: 0;
}

/* =====================
   移动端样式适配
   ===================== */
/* 底部抽屉：标题栏和分享弹窗一样，下面一条细线；内容和底部留同样的边距 */
:global(.file-picker-drawer .el-drawer__header) {
  margin-bottom: 0;
  padding: 16px;
  border-bottom: 1px solid var(--el-border-color-lighter);
}

:global(.file-picker-drawer .el-drawer__body) {
  display: flex;
  flex-direction: column;
  padding: 4px 16px 0;
  overflow: hidden;
}

:global(.file-picker-drawer .el-drawer__footer) {
  padding: 12px 16px calc(12px + env(safe-area-inset-bottom, 0px));
}

.perm-tag {
  flex-shrink: 0;
}

@media (max-width: 767px) {
  .footer-bar {
    flex-direction: column;
    gap: 12px;
    align-items: stretch;
  }

  .download-info {
    max-width: 100%;
    margin-right: 0;
  }

  /* 「下载到 路径 [可写入]」一行（路径长了省略），勾选框在下一行 */
  .download-target {
    flex-direction: column;
    align-items: stretch;
    gap: 6px;
    margin-bottom: 4px;
  }

  .download-path {
    font-size: 13px;
  }

  /* 按钮排一行平分宽度，主按钮在最右 */
  .actions {
    width: 100%;
    display: flex;
    gap: 8px;

    .el-button {
      flex: 1;
      min-width: 0;
      margin: 0;
      padding: 0 8px;
    }
  }

  .selected-info {
    max-width: 100%;
    text-align: center;
  }


}
</style>