<template>
  <!-- 右下角任务按钮：网盘下载 / 上传 + 本地文件任务（上传、复制移动压缩、解压、安装），带记录 -->
  <el-popover
      v-model:visible="open"
      trigger="click"
      :hide-after="0"
      transition="task-pop-fade"
      placement="top-end"
      :width="440"
      :popper-class="isMobile ? 'task-fab-popper is-full' : 'task-fab-popper'"
  >
    <template #reference>
      <button
          type="button"
          class="task-fab"
          :class="{ 'is-mobile': isMobile, busy, failed }"
          :aria-label="running > 0 ? `${running} 个任务进行中` : '任务'"
      >
        <span class="task-fab__icon">
          <el-icon :size="22"><Tickets /></el-icon>
          <span v-if="running > 0" class="task-fab__count">{{ running > 99 ? '99+' : running }}</span>
        </span>
      </button>
    </template>

    <div class="task-pop">
      <div class="task-pop__head">
        <!-- 左上角切换：默认只看进行中，点「全部」连记录一起看 -->
        <el-button size="small" type="primary" plain @click="showAll = !showAll">{{ showAll ? '全部' : '进行中' }}</el-button>
        <span class="task-pop__actions">
          <el-button v-if="showAll && local.history.length" class="task-pop__clear" size="small" type="danger" plain @click="local.clearHistory()">清空记录</el-button>
          <el-button v-if="isMobile" class="task-pop__close" :icon="Close" link aria-label="关闭" @click="open = false" />
        </span>
      </div>

      <div class="task-pop__list">
          <!-- 网盘下载 / 上传：逐个任务，单独暂停 / 继续 -->
          <template v-for="g in netGroups" :key="g.path">
            <div v-for="t in g.active" :key="t.id" class="task-row task-row--live">
              <div class="task-row__body">
                <div class="task-row__line">
                  <span class="task-row__name" :title="t.name">{{ g.verb }} {{ t.name }}</span>
                </div>
                <div class="task-row__line">
                  <div class="task-bar" :class="{ paused: t.paused }"><span :style="{ width: `${t.percent}%` }" /></div>
                </div>
                <div class="task-row__sub">
                  <span class="task-row__subtext">{{ t.paused ? '已暂停' : netSpeed(t) }}</span>
                  <span class="task-row__pct">{{ t.percent }}%</span>
                </div>
              </div>
              <el-button
                  class="task-row__action"
                  size="small"
                  :type="t.paused ? 'primary' : 'warning'"
                  plain
                  :disabled="busyId === t.id"
                  @click="toggleOne(t)"
              >{{ t.paused ? '继续' : '暂停' }}</el-button>
            </div>
            <div v-if="g.remaining > g.active.length" class="task-row__more">
              还有 {{ g.remaining - g.active.length }} 个，<el-button link type="primary" size="small" @click="go(g.path)">去{{ g.label }}查看</el-button>
            </div>
          </template>

          <!-- 浏览器上传到主机 -->
          <div v-for="u in liveUploads" :key="`up${u.id}`" class="task-row task-row--live">
            <div class="task-row__body">
              <div class="task-row__line">
                <span class="task-row__name" :title="u.name">上传 {{ u.name }}</span>
              </div>
              <div class="task-row__line">
                <div class="task-bar"><span :style="{ width: `${u.size ? Math.floor((u.loaded / u.size) * 100) : 100}%` }" /></div>
              </div>
              <div class="task-row__sub">
                <span class="task-row__subtext">{{ [local.speedText(`up${u.id}`, u.loaded, u.size)].filter(Boolean).join(' · ') }}</span>
                <span class="task-row__pct">{{ u.size ? Math.floor((u.loaded / u.size) * 100) : 100 }}%</span>
              </div>
            </div>
            <el-button class="task-row__action" size="small" type="danger" plain @click="local.cancelUpload(u)">取消</el-button>
          </div>

          <!-- 复制 / 移动 / 压缩 -->
          <div v-for="j in livePastes" :key="`op${j.id}`" class="task-row task-row--live">
            <div class="task-row__body">
              <div class="task-row__line">
                <span class="task-row__name" :title="j.title">{{ JOB_VERB[j.kind] }} {{ j.title }}</span>
              </div>
              <div class="task-row__line">
                <div class="task-bar"><span :style="{ width: `${jobPercent(j)}%` }" /></div>
              </div>
              <div class="task-row__sub">
                <span class="task-row__subtext">{{ [local.speedText(j.id, j.done_bytes, j.total_bytes)].filter(Boolean).join(' · ') }}</span>
                <span class="task-row__pct">{{ jobPercent(j) }}%</span>
              </div>
            </div>
            <el-button class="task-row__action" size="small" type="danger" plain @click="local.cancelJob(j.id)">取消</el-button>
          </div>

          <!-- 解压 -->
          <div v-for="j in liveExtracts" :key="`ex${j.id}`" class="task-row task-row--live">
            <div class="task-row__body">
              <div class="task-row__line">
                <span class="task-row__name" :title="j.archive">解压 {{ baseName(j.archive) }}</span>
              </div>
              <div class="task-row__line">
                <div class="task-bar"><span :style="{ width: `${jobPercent(j)}%` }" /></div>
              </div>
              <div class="task-row__sub">
                <span class="task-row__subtext">{{ [local.speedText(j.id, j.done_bytes, j.total_bytes)].filter(Boolean).join(' · ') }}</span>
                <span class="task-row__pct">{{ jobPercent(j) }}%</span>
              </div>
            </div>
            <el-button class="task-row__action" size="small" type="danger" plain @click="local.cancelExtract(j.archive)">取消</el-button>
          </div>

          <!-- pkg 安装（主机后台安装，这里只显示） -->
          <div v-for="j in liveInstalls" :key="`in${j.id}`" class="task-row task-row--live">
            <div class="task-row__body">
              <div class="task-row__line">
                <span class="task-row__name" :title="j.name">安装 {{ j.name }}</span>
              </div>
              <div class="task-row__line">
                <div class="task-bar"><span :style="{ width: `${jobPercent(j)}%` }" /></div>
              </div>
              <div class="task-row__sub">
                <span class="task-row__subtext">{{ [[stageText(j.stage), local.speedText(j.id, j.done_bytes, j.total_bytes)].filter(Boolean).join(' · ')].filter(Boolean).join(' · ') }}</span>
                <span class="task-row__pct">{{ jobPercent(j) }}%</span>
              </div>
            </div>
          </div>

        <!-- 记录：任务结束时记在浏览器里，最新的在前 -->
        <template v-if="showAll">
          <div v-for="h in records.slice(0, RECORD_LIMIT)" :key="h.id" class="task-row task-row--record">
            <span class="task-row__icon" :class="h.status">
              <el-icon :size="16"><component :is="VERB_ICON[h.verb] || Document" /></el-icon>
            </span>
            <div class="task-row__body">
              <div class="task-row__name" :title="h.name">{{ h.name }}</div>
              <div class="task-row__sub">
                <span>{{ h.verb }}</span>
                <span v-if="h.at">· {{ formatTime(h.at) }}</span>
                <span v-if="h.error" class="task-row__error" :title="h.error">· {{ h.error }}</span>
              </div>
            </div>
            <el-tag class="task-row__action" :type="STATUS[h.status].type" disable-transitions>{{ STATUS[h.status].text }}</el-tag>
            <el-button class="task-row__action" size="small" type="danger" plain @click="local.removeRecord(h.id)">删除</el-button>
          </div>
        </template>

        <div v-if="isEmpty" class="task-pop__empty">{{ showAll ? '没有任务' : '没有进行中的任务' }}</div>
      </div>
    </div>
  </el-popover>
</template>

<script setup lang="ts">
import { computed, onMounted, ref, watch } from 'vue'
import { storeToRefs } from 'pinia'
import { useRouter } from 'vue-router'
import { Close, Tickets, Download, Upload, UploadFilled, CopyDocument, Rank, Files, FolderOpened, Box, Document } from '@element-plus/icons-vue'
import { ElMessage } from 'element-plus'
import { pauseDownload, resumeDownload, pauseFolderDownload, resumeFolderDownload } from '@/api/download'
import { pauseUpload, resumeUpload } from '@/api/upload'
import type { SummaryItem } from '@/api/taskSummary'
import { formatSpeed } from '@/api/utils'
import { formatETA } from '@/utils/backupStatus'
import { useTaskSummaryStore } from '@/stores/taskSummary'
import { useLocalTasksStore, JOB_VERB, jobPercent, stageText, type TaskRecord } from '@/stores/localTasks'
import { useIsMobile } from '@/utils/responsive'

const baseName = (p: string) => p.split(/[\\/]/).pop() || p
const RECORD_LIMIT = 100
const STATUS: Record<TaskRecord['status'], { text: string; type: 'success' | 'danger' | 'info' }> = {
  done: { text: '完成', type: 'success' },
  failed: { text: '失败', type: 'danger' },
  cancelled: { text: '已取消', type: 'info' },
}
const VERB_ICON: Record<string, unknown> = {
  下载: Download, 网盘上传: UploadFilled, 上传: Upload, 复制: CopyDocument, 移动: Rank, 压缩: Files, 解压: FolderOpened, 安装: Box,
}
// 今天的只显示时间，更早的带日期
const formatTime = (sec: number) => {
  const d = new Date(sec * 1000)
  const t = d.toLocaleTimeString('zh-CN', { hour12: false, hour: '2-digit', minute: '2-digit' })
  return d.toDateString() === new Date().toDateString() ? `今天 ${t}` : `${d.getMonth() + 1}月${d.getDate()}日 ${t}`
}

const router = useRouter()
const isMobile = useIsMobile()
const open = ref(false)
// 默认只看没完成的；右上角「全部」连记录一起看
const showAll = ref(false)

const summary = useTaskSummaryStore()
const { download, upload, downloadIndicator, uploadIndicator } = storeToRefs(summary)
const local = useLocalTasksStore()
onMounted(() => local.start())

// ===== 网盘下载 / 上传：未结束的任务来自汇总接口（后端最多给 50 个），不拉完整列表 =====
interface NetTask { id: string; kind: SummaryItem['kind']; name: string; percent: number; speed: number; paused: boolean; left: number }
const pct = (done = 0, total = 0) => total > 0 ? Math.min(100, Math.floor((done / total) * 100)) : 0
const toNet = (items: SummaryItem[] | undefined): NetTask[] => (items ?? []).map(i => ({
  id: i.id, kind: i.kind, name: i.name, percent: pct(i.done_bytes, i.total_bytes), speed: i.speed, paused: i.paused,
  left: Math.max(0, i.total_bytes - i.done_bytes),
}))

watch(open, (v) => {
  if (v) showAll.value = false
})

const netGroups = computed(() => [
  { path: '/downloads', label: '下载管理', verb: '下载', active: toNet(download.value?.items), remaining: download.value?.remaining ?? 0 },
  { path: '/uploads', label: '上传管理', verb: '网盘上传', active: toNet(upload.value?.items), remaining: upload.value?.remaining ?? 0 },
])

const busyId = ref('')
async function toggleOne(t: NetTask) {
  const fn = t.kind === 'folder'
    ? (t.paused ? resumeFolderDownload : pauseFolderDownload)
    : t.kind === 'file'
      ? (t.paused ? resumeDownload : pauseDownload)
      : (t.paused ? resumeUpload : pauseUpload)
  busyId.value = t.id
  try {
    await fn(t.id)
    await summary.refresh()
  } catch (error: any) {
    ElMessage.error(error.message || '操作失败')
  } finally {
    busyId.value = ''
  }
}

// ===== 本地任务：进行中的在各自列表里，结束的进记录 =====
const liveUploads = computed(() => local.uploads.filter(u => !u.done && !u.error))
const livePastes = computed(() => local.pasteJobs.filter(j => j.status === 'running'))
const liveExtracts = computed(() => local.extractJobs.filter(j => j.status === 'running'))
const liveInstalls = computed(() => local.shownInstalls.filter(j => j.status === 'running'))

const records = computed(() => local.history)

// 按钮上的数字：网盘未完成（汇总接口，面板没打开也准）+ 本地进行中
const running = computed(() => (downloadIndicator.value?.remaining ?? 0) + (uploadIndicator.value?.remaining ?? 0) + local.runningCount)
// 外圈转动：有真在跑的（全部暂停时不转）
const busy = computed(() =>
  [downloadIndicator.value, uploadIndicator.value].some(i => i && !i.paused) || local.runningCount > 0)
const failed = computed(() => (downloadIndicator.value?.failed ?? 0) + (uploadIndicator.value?.failed ?? 0) > 0)

const isEmpty = computed(() => {
  const live = netGroups.value.reduce((n, g) => n + g.active.length, 0) +
    liveUploads.value.length + livePastes.value.length + liveExtracts.value.length + liveInstalls.value.length
  return showAll.value ? live + records.value.length === 0 : live === 0
})

// 进度条下面：速度 · 剩余时间（与本地任务同一格式）
function netSpeed(t: NetTask): string {
  return t.speed > 0 && t.left > 0 ? `${formatSpeed(t.speed)} · 剩余 ${formatETA(t.left, t.speed)}` : formatSpeed(t.speed)
}

function go(path: string) {
  open.value = false
  router.push(path)
}
</script>

<style scoped lang="scss">
.task-fab {
  position: fixed;
  right: 24px;
  bottom: 24px;
  z-index: 1500;
  width: 52px;
  height: 52px;
  border: none;
  border-radius: 50%;
  background: var(--el-color-primary);
  color: #fff;
  display: flex;
  align-items: center;
  justify-content: center;
  cursor: pointer;
  box-shadow: 0 6px 16px rgba(64, 158, 255, 0.35);
  transition: transform 0.15s, box-shadow 0.15s;

  &:hover {
    transform: translateY(-1px);
    box-shadow: 0 8px 20px rgba(64, 158, 255, 0.45);
  }

  // 有进行中的任务：外圈一道转动的弧
  &.busy::after {
    content: '';
    position: absolute;
    inset: -4px;
    border-radius: 50%;
    border: 2px solid transparent;
    border-top-color: var(--el-color-primary);
    animation: task-fab-spin 1.2s linear infinite;
  }

  // 手机：让开底部导航栏（56px）
  &.is-mobile {
    right: 16px;
    bottom: calc(56px + 16px + env(safe-area-inset-bottom, 0px));
    width: 44px;
    height: 44px;

    .el-icon {
      font-size: 19px !important;
    }
  }

  &__icon {
    position: relative;
    display: flex;
  }

  // 进行中的任务数：按钮里、图标右上角
  &__count {
    position: absolute;
    top: -8px;
    left: calc(100% - 8px);
    min-width: 16px;
    height: 16px;
    padding: 0 4px;
    box-sizing: border-box;
    border-radius: 8px;
    background: #fff;
    color: var(--el-color-primary);
    font-size: 10px;
    font-weight: 700;
    line-height: 16px;
    text-align: center;
    white-space: nowrap;
    font-variant-numeric: tabular-nums;
  }

  // 有失败的任务：红色外圈提示
  &.failed {
    box-shadow: 0 0 0 2px var(--el-color-danger), 0 6px 16px rgba(64, 158, 255, 0.35);
  }
}

@keyframes task-fab-spin {
  to {
    transform: rotate(360deg);
  }
}

@media (prefers-reduced-motion: reduce) {
  .task-fab.busy::after {
    animation: none;
  }
}

.task-pop {
  &__head {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 8px;
    margin-bottom: 12px;
    // 与卡片右边对齐：列表给滚动条留了 12px、又往外借了 6px
    padding-right: 6px;
  }


  &__empty {
    padding: 16px 0;
    text-align: center;
    color: var(--el-text-color-secondary);
    font-size: 13px;
  }

  &__actions {
    display: flex;
    align-items: center;
    gap: 8px;

    .el-button + .el-button {
      margin-left: 0;
    }
  }

  &__close {
    font-size: 20px;
  }

  &__list {
    max-height: min(60vh, 480px);
    overflow-y: auto;
    // macOS 的悬浮滚动条不占位，会盖住右边的标签和时间：留出滚动条的宽度
    padding-right: 12px;
    margin-right: -6px;
  }
}

.task-row {
  padding: 10px 12px;
  margin-bottom: 8px;
  border-radius: 10px;
  background: var(--el-fill-color-lighter);
  font-size: 13px;
  transition: background 0.15s;

  &:hover {
    background: var(--el-fill-color-light);
  }

  // 进行中：名称 + 进度 | 右侧垂直居中的按钮；记录：图标 | 名称 + 类型·时间 | 状态
  &--live,
  &--record {
    position: relative;
    display: flex;
    align-items: center;
    gap: 10px;
    min-height: 64px;
    box-sizing: border-box;
  }

  &__icon {
    flex-shrink: 0;
    width: 32px;
    height: 32px;
    border-radius: 50%;
    display: flex;
    align-items: center;
    justify-content: center;
    color: var(--el-color-success);
    background: var(--el-color-success-light-9);

    &.failed {
      color: var(--el-color-danger);
      background: var(--el-color-danger-light-9);
    }

    &.cancelled {
      color: var(--el-color-info);
      background: var(--el-fill-color);
    }
  }

  // 卡片右侧的按钮 / 状态标签一样大
  &__action {
    flex-shrink: 0;
    min-width: 56px;
    height: 24px;
    justify-content: center;
    font-size: 12px;
  }

  &__body {
    flex: 1;
    min-width: 0;

    // 卡片里的行不撑高：进行中的卡片和记录卡片一样高
    .task-row__line {
      min-height: 20px;
    }

    .task-row__line + .task-row__line {
      margin-top: 4px;
    }
  }

  &__sub {
    display: flex;
    gap: 4px;
    margin-top: 2px;
    font-size: 12px;
    color: var(--el-text-color-secondary);
    white-space: nowrap;
    overflow: hidden;

    .task-row__error {
      max-width: none;
      font-size: 12px;
    }
  }


  &__more {
    margin-top: 6px;
    padding-left: 12px;
    font-size: 12px;
    color: var(--el-text-color-secondary);
  }

  &__line {
    display: flex;
    align-items: center;
    gap: 8px;
    min-height: 24px;

    .el-button + .el-button {
      margin-left: 0;
    }
  }

  &__name {
    flex: 1;
    font-weight: 500;
    color: var(--el-text-color-primary);
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  &__progress {
    flex: 1;
    min-width: 0;
  }

  &__meta,
  &__error {
    flex-shrink: 1;
    min-width: 0;
    max-width: 55%;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
    font-size: 12px;
    font-variant-numeric: tabular-nums;
    color: var(--el-text-color-secondary);
  }

  &__error {
    flex: 1;
    max-width: none;
    color: var(--el-color-danger);
  }

  // 进度条下方：左边速度 / 剩余时间，右边百分比
  &__subtext {
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
  }

  &__pct {
    flex-shrink: 0;
    margin-left: auto;
    font-variant-numeric: tabular-nums;
  }

  &__time {
    margin-left: auto;
    flex-shrink: 0;
  }
}

// 网盘汇总行的进度条（与 el-progress 同高）
.task-bar {
  position: relative;
  flex: 1;
  height: 6px;
  border-radius: 3px;
  background: var(--el-fill-color-dark);
  overflow: hidden;

  span {
    position: absolute;
    left: 0;
    top: 0;
    bottom: 0;
    border-radius: 3px;
    background: var(--el-color-success);
    transition: width 0.4s ease;
  }

  &.paused span {
    background: var(--el-color-info);
  }

  &.indeterminate span {
    width: 30%;
    animation: task-bar-slide 1.4s ease-in-out infinite;
  }
}

@keyframes task-bar-slide {
  from {
    left: -30%;
  }
  to {
    left: 100%;
  }
}
</style>

<style lang="scss">
// 点空白处关闭要跟手：el-popover 默认关闭前等 200ms，再淡出 200ms
.task-pop-fade-enter-active,
.task-pop-fade-leave-active {
  transition: opacity 0.1s;
}

.task-pop-fade-enter-from,
.task-pop-fade-leave-to {
  opacity: 0;
}

// 手机：任务面板全屏（popover 挂在 body 上，scoped 样式管不到）
.task-fab-popper.is-full {
  position: fixed !important;
  inset: 0 !important;
  width: auto !important;
  transform: none !important;
  margin: 0 !important;
  border: none;
  border-radius: 0;
  padding: calc(12px + env(safe-area-inset-top, 0px)) 16px calc(12px + env(safe-area-inset-bottom, 0px));
  display: flex;
  flex-direction: column;

  .el-popper__arrow {
    display: none;
  }

  .task-pop {
    flex: 1;
    min-height: 0;
    display: flex;
    flex-direction: column;
  }

  .task-pop__list {
    flex: 1;
    max-height: none;
  }

  // 按钮跟在标签后面，关闭按钮单独靠右
  .task-pop__head {
    justify-content: flex-start;
  }

  .task-pop__actions {
    flex: 1;
  }

  // 清空记录排在按钮组最后（在「进行中 / 全部」右边）
  .task-pop__clear {
    order: 1;
  }

  .task-pop__actions .task-pop__close {
    order: 2;
    margin-left: auto !important; // 压过按钮间去间距的 margin-left: 0
  }
}
</style>
