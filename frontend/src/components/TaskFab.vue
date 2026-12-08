<template>
  <!-- 右下角任务按钮：网盘下载 / 上传汇总 + 本地文件任务（上传、复制移动、解压、安装）。没有任务时不显示 -->
  <el-popover
      v-if="hasAny || open"
      v-model:visible="open"
      trigger="click"
      placement="top-end"
      :width="isMobile ? 'calc(100vw - 24px)' : 420"
      popper-class="task-fab-popper"
  >
    <template #reference>
      <button
          type="button"
          class="task-fab"
          :class="{ 'is-mobile': isMobile, busy: running > 0 }"
          :aria-label="running > 0 ? `${running} 个任务进行中` : '任务'"
      >
        <el-icon :size="22"><List /></el-icon>
        <span v-if="running > 0 || failed" class="task-fab__badge" :class="{ failed }">{{ running > 99 ? '99+' : running || '!' }}</span>
      </button>
    </template>

    <div class="task-pop">
      <div class="task-pop__title">任务</div>

      <div v-if="!hasAny" class="task-pop__empty">没有进行中的任务</div>

      <div class="task-pop__list">
        <!-- 网盘下载 / 上传：只显示汇总，详情和操作在各自的管理页 -->
        <div v-for="n in netRows" :key="n.path" class="task-row">
          <div class="task-row__line">
            <span class="task-row__name">{{ n.label }} {{ n.ind.completed }}/{{ n.ind.total }}</span>
            <span v-if="n.ind.failed > 0" class="task-row__error">失败 {{ n.ind.failed }}</span>
            <el-button size="small" link type="primary" @click="go(n.path)">查看</el-button>
          </div>
          <div class="task-row__line">
            <div class="task-bar" :class="{ indeterminate: n.ind.percent === null, paused: n.ind.paused }">
              <span :style="n.ind.percent === null ? undefined : { width: `${n.ind.percent}%` }" />
            </div>
            <span class="task-row__meta">{{ n.ind.paused ? '已暂停' : formatSpeed(n.ind.speed) }} · {{ n.ind.percent === null ? '扫描中' : `${n.ind.percent}%` }}</span>
          </div>
        </div>

        <!-- 浏览器上传到主机 -->
        <div v-for="u in local.uploads" :key="`up${u.id}`" class="task-row">
          <div class="task-row__line">
            <span class="task-row__name" :title="u.name">上传 {{ u.name }}</span>
            <el-button v-if="u.done || u.error" size="small" link @click="local.dropUpload(u)">{{ u.done ? '完成' : '关闭' }}</el-button>
          </div>
          <div class="task-row__line">
            <el-progress
                :percentage="u.size ? Math.floor((u.loaded / u.size) * 100) : 100"
                :status="u.error ? 'exception' : u.done ? 'success' : undefined"
                :stroke-width="6"
                class="task-row__progress"
            />
            <span v-if="u.error" class="task-row__error">{{ u.error }}</span>
            <span v-else-if="!u.done" class="task-row__meta">{{ local.speedText(`up${u.id}`, u.loaded, u.size) }}</span>
          </div>
        </div>

        <!-- 复制 / 移动 / 压缩 -->
        <div v-for="j in local.pasteJobs" :key="`op${j.id}`" class="task-row">
          <div class="task-row__line">
            <span class="task-row__name" :title="j.title">{{ JOB_VERB[j.kind] }} {{ j.title }}</span>
            <el-button v-if="j.status === 'running'" size="small" link type="danger" @click="local.cancelJob(j.id)">取消</el-button>
            <el-button v-else size="small" link @click="local.dismissed.add(j.id)">{{ j.status === 'done' ? '完成' : '关闭' }}</el-button>
          </div>
          <div class="task-row__line">
            <el-progress
                :percentage="jobPercent(j)"
                :status="j.status === 'failed' ? 'exception' : j.status === 'done' ? 'success' : undefined"
                :stroke-width="6"
                class="task-row__progress"
            />
            <span v-if="j.error" class="task-row__error">{{ j.error }}</span>
            <span v-else-if="j.status === 'running'" class="task-row__meta">{{ local.speedText(j.id, j.done_bytes, j.total_bytes) }}</span>
          </div>
        </div>

        <!-- 解压 -->
        <div v-for="j in local.extractJobs" :key="`ex${j.id}`" class="task-row">
          <div class="task-row__line">
            <span class="task-row__name" :title="j.archive">解压 {{ baseName(j.archive) }}</span>
            <el-button v-if="j.status === 'running'" size="small" link type="danger" @click="local.cancelExtract(j.archive)">取消</el-button>
            <el-button v-else size="small" link @click="local.dropFinished(j.id)">{{ j.status === 'done' ? '完成' : '关闭' }}</el-button>
          </div>
          <div class="task-row__line">
            <el-progress
                :percentage="jobPercent(j)"
                :status="j.status === 'failed' ? 'exception' : j.status === 'done' ? 'success' : undefined"
                :stroke-width="6"
                class="task-row__progress"
            />
            <span v-if="j.status === 'running'" class="task-row__meta">{{ local.speedText(j.id, j.done_bytes, j.total_bytes) }}</span>
            <span v-else-if="j.status !== 'done'" class="task-row__error">{{ j.error || '解压失败' }}</span>
          </div>
        </div>

        <!-- pkg 安装（主机后台安装，这里只显示） -->
        <div v-for="j in local.shownInstalls" :key="`in${j.id}`" class="task-row">
          <div class="task-row__line">
            <span class="task-row__name" :title="j.name">安装 {{ j.name }}</span>
            <el-button v-if="j.status !== 'running'" size="small" link @click="local.dismissed.add(j.id)">{{ j.status === 'done' ? '完成' : '关闭' }}</el-button>
          </div>
          <div class="task-row__line">
            <el-progress
                :percentage="jobPercent(j)"
                :status="j.status === 'failed' ? 'exception' : j.status === 'done' ? 'success' : undefined"
                :stroke-width="6"
                class="task-row__progress"
            />
            <span v-if="j.error" class="task-row__error">{{ j.error }}</span>
            <span v-else-if="j.status === 'running'" class="task-row__meta">{{ [stageText(j.stage), local.speedText(j.id, j.done_bytes, j.total_bytes)].filter(Boolean).join(' · ') }}</span>
            <span v-else-if="j.status === 'untracked'" class="task-row__meta">已交给主机，进度看主机通知</span>
          </div>
        </div>
      </div>
    </div>
  </el-popover>
</template>

<script setup lang="ts">
import { computed, onMounted, ref } from 'vue'
import { storeToRefs } from 'pinia'
import { useRouter } from 'vue-router'
import { List } from '@element-plus/icons-vue'
import { formatSpeed } from '@/api/utils'
import { useTaskSummaryStore, type TransferIndicator } from '@/stores/taskSummary'
import { useLocalTasksStore, JOB_VERB, jobPercent, stageText } from '@/stores/localTasks'
import { useIsMobile } from '@/utils/responsive'

const baseName = (p: string) => p.split(/[\\/]/).pop() || p

const router = useRouter()
const isMobile = useIsMobile()
const open = ref(false)

const summary = useTaskSummaryStore()
const { downloadIndicator, uploadIndicator } = storeToRefs(summary)
const local = useLocalTasksStore()
onMounted(() => local.start())

const netRows = computed(() => {
  const rows: { label: string; path: string; ind: TransferIndicator }[] = []
  if (downloadIndicator.value) rows.push({ label: '网盘下载', path: '/downloads', ind: downloadIndicator.value })
  if (uploadIndicator.value) rows.push({ label: '网盘上传', path: '/uploads', ind: uploadIndicator.value })
  return rows
})

const running = computed(() =>
  netRows.value.reduce((n, r) => n + r.ind.remaining, 0) + local.runningCount)

const failed = computed(() =>
  netRows.value.some(r => r.ind.failed > 0) ||
  local.uploads.some(u => u.error) ||
  local.pasteJobs.some(j => j.status === 'failed') ||
  local.extractJobs.some(j => j.status === 'failed') ||
  local.shownInstalls.some(j => j.status === 'failed'))

const hasAny = computed(() => netRows.value.length > 0 || local.taskCount > 0)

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
  }

  &__badge {
    position: absolute;
    top: -2px;
    right: -2px;
    min-width: 18px;
    height: 18px;
    padding: 0 5px;
    border-radius: 9px;
    background: #fff;
    color: var(--el-color-primary);
    font-size: 11px;
    font-weight: 600;
    line-height: 18px;
    font-variant-numeric: tabular-nums;
    box-shadow: 0 0 0 1.5px var(--el-color-primary);
    box-sizing: border-box;

    &.failed {
      background: var(--el-color-danger);
      color: #fff;
      box-shadow: 0 0 0 1.5px #fff;
    }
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
  &__title {
    font-weight: 600;
    font-size: 14px;
    margin-bottom: 8px;
  }

  &__empty {
    padding: 16px 0;
    text-align: center;
    color: var(--el-text-color-secondary);
    font-size: 13px;
  }

  &__list {
    max-height: min(60vh, 480px);
    overflow-y: auto;
  }
}

.task-row {
  padding: 8px 0;
  font-size: 13px;

  & + & {
    border-top: 1px solid var(--el-border-color-lighter);
  }

  &__line {
    display: flex;
    align-items: center;
    gap: 8px;
    min-height: 22px;
  }

  &__name {
    flex: 1;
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
    color: var(--el-color-danger);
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
