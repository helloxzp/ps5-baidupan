<template>
  <!-- 本地文件操作的界面：剪贴板条、任务列表、各个弹窗。状态和逻辑在 useLocalFileOps -->
  <!-- 剪贴板 -->
  <div v-if="ops.clipboard" class="clipboard-bar">
    <el-icon class="clipboard-bar__icon">
      <Scissor v-if="ops.clipboard.mode === 'move'" />
      <CopyDocument v-else />
    </el-icon>
    <span class="clipboard-bar__text">已{{ ops.clipboard.mode === 'move' ? '剪切' : '复制' }} {{ ops.clipboardLabel }}，进入目标文件夹后粘贴</span>
    <el-button type="primary" size="small" :disabled="ops.readOnly" @click="ops.paste">{{ ops.readOnly ? '这里只读' : '粘贴到这里' }}</el-button>
    <el-button size="small" text @click="ops.clipboard = null">取消</el-button>
  </div>

  <!-- 任务列表（上传 / 复制移动 / 解压 / 安装）：两个以上时默认折叠，只显示一个（优先进行中的），点标题展开 -->
  <div v-if="ops.taskCount > 0" class="task-panel" :class="{ 'is-mobile': isMobile }">
    <div v-if="ops.taskCount > 1" class="task-panel__head" @click="ops.toggleTasks">
      <el-icon :class="['task-panel__arrow', { collapsed: ops.tasksCollapsed }]"><ArrowDown /></el-icon>
      <span>{{ ops.taskCount }} 个任务<template v-if="ops.runningCount">，{{ ops.runningCount }} 个进行中</template></span>
      <span class="task-panel__toggle">{{ ops.tasksCollapsed ? '展开' : '收起' }}</span>
    </div>
    <div class="task-panel__body">
    <!-- 上传进度 -->
    <div v-if="ops.uploads.length > 0" v-show="!ops.showOneTask || ops.oneTaskKey.startsWith('up')" class="upload-list">
      <div v-for="u in ops.uploads" v-show="!ops.showOneTask || ops.oneTaskKey === `up${u.id}`" :key="u.id" class="upload-item">
        <span class="upload-name">{{ u.name }}</span>
        <el-progress
            :percentage="u.size ? Math.floor((u.loaded / u.size) * 100) : 100"
            :status="u.error ? 'exception' : u.done ? 'success' : undefined"
            :show-text="!u.done"
            :stroke-width="6"
            class="upload-progress"
        />
        <div class="task-tail">
          <el-button v-if="u.done" size="small" type="success" @click="ops.uploads = ops.uploads.filter(x => x !== u)">完成</el-button>
          <span v-if="!u.done && !u.error" class="task-speed">{{ ops.speedText(`up${u.id}`, u.loaded, u.size) }}</span>
          <span v-if="u.error" class="upload-error">{{ u.error }}</span>
        </div>
      </div>
    </div>

    <!-- 复制 / 移动进度 -->
    <div v-if="ops.pasteJobs.length > 0" v-show="!ops.showOneTask || ops.oneTaskKey.startsWith('op')" class="upload-list">
      <div v-for="j in ops.pasteJobs" v-show="!ops.showOneTask || ops.oneTaskKey === `op${j.id}`" :key="j.id" class="upload-item">
        <span class="upload-name">{{ ops.JOB_VERB[j.kind] }} {{ j.title }}</span>
        <el-progress
            :percentage="ops.jobPercent(j)"
            :status="j.status === 'failed' ? 'exception' : j.status === 'done' ? 'success' : undefined"
            :show-text="j.status !== 'done'"
            :stroke-width="6"
            class="upload-progress"
        />
        <div class="task-tail">
          <el-button v-if="j.status === 'done'" size="small" type="success" @click="ops.dismissed.add(j.id)">完成</el-button>
          <span v-if="j.status === 'running'" class="task-speed">{{ ops.speedText(j.id, j.done_bytes, j.total_bytes) }}</span>
          <el-button v-if="j.status === 'running'" size="small" type="danger" @click="ops.cancelJob(j.id)">取消</el-button>
          <span v-if="j.error" class="upload-error">{{ j.error }}</span>
        </div>
      </div>
    </div>

    <!-- 解压进度 -->
    <div v-if="ops.extractJobs.length > 0" v-show="!ops.showOneTask || ops.oneTaskKey.startsWith('ex')" class="upload-list">
      <div v-for="j in ops.extractJobs" v-show="!ops.showOneTask || ops.oneTaskKey === `ex${j.id}`" :key="j.id" class="upload-item">
        <span class="upload-name" :title="j.archive">解压 {{ baseName(j.archive) }}</span>
        <el-progress
            :percentage="j.status === 'done' ? 100 : j.total_bytes > 0 ? Math.floor((j.done_bytes / j.total_bytes) * 100) : 0"
            :status="j.status === 'failed' ? 'exception' : j.status === 'done' ? 'success' : undefined"
            :show-text="j.status !== 'done'"
            :stroke-width="6"
            class="upload-progress"
        />
        <div class="task-tail">
          <template v-if="j.status === 'running'">
            <span class="task-speed">{{ ops.speedText(j.id, j.done_bytes, j.total_bytes) }}</span>
            <el-button size="small" type="danger" @click="ops.handleExtract({ path: j.archive, name: baseName(j.archive) })">取消</el-button>
          </template>
          <el-button v-else-if="j.status === 'done'" size="small" type="success" @click="ops.dropFinished(j.id)">完成</el-button>
          <template v-else>
            <span class="upload-error">{{ j.error || '解压失败' }}</span>
            <el-button size="small" @click="ops.dropFinished(j.id)">关闭</el-button>
          </template>
        </div>
      </div>
    </div>

    <!-- 安装进度（主机后台安装，这里只显示） -->
    <div v-if="ops.shownInstalls.length > 0" v-show="!ops.showOneTask || ops.oneTaskKey.startsWith('in')" class="upload-list">
      <div v-for="j in ops.shownInstalls" v-show="!ops.showOneTask || ops.oneTaskKey === `in${j.id}`" :key="j.id" class="upload-item">
        <span class="upload-name" :title="j.name">安装 {{ j.name }}</span>
        <el-progress
            :percentage="j.status === 'done' ? 100 : j.total_bytes > 0 ? Math.floor((j.done_bytes / j.total_bytes) * 100) : 0"
            :status="j.status === 'failed' ? 'exception' : j.status === 'done' ? 'success' : undefined"
            :show-text="j.status !== 'done'"
            :stroke-width="6"
            class="upload-progress"
        />
        <div class="task-tail">
          <el-button v-if="j.status === 'done'" size="small" type="success" @click="ops.dismissed.add(j.id)">完成</el-button>
          <span v-if="j.status === 'running'" class="task-speed">{{ [ops.stageText(j.stage), ops.speedText(j.id, j.done_bytes, j.total_bytes)].filter(Boolean).join(' · ') }}</span>
          <span v-else-if="j.status === 'untracked'" class="task-speed">已交给主机，进度看主机通知</span>
          <span v-if="j.error" class="upload-error">{{ j.error }}</span>
        </div>
      </div>
    </div>
    </div>
  </div>

  <!-- 弹窗都挂到 body：在文件浏览弹窗里打开时不会被外层弹窗裁住 -->
  <el-dialog v-model="ops.preview.visible" :width="isMobile ? '95%' : '70%'" destroy-on-close append-to-body class="preview-dialog">
    <template #header>
      <div class="preview-header">
        <div class="preview-header__icon" :class="`is-${ops.preview.kind}`">
          <el-icon :size="20"><Picture v-if="ops.preview.kind === 'image'" /><Document v-else /></el-icon>
        </div>
        <div class="preview-header__info">
          <div class="preview-header__name" :title="ops.preview.name">{{ ops.preview.name }}</div>
          <div class="preview-header__meta">{{ formatFileSize(ops.preview.size) }} · {{ ops.preview.kind === 'image' ? '图片' : '文本' }}</div>
        </div>
        <el-button type="primary" size="small" class="preview-header__action" @click="ops.download(ops.preview.path)">
          <el-icon><Download /></el-icon><span>下载</span>
        </el-button>
      </div>
    </template>
    <div v-loading="ops.preview.loading" class="preview-body">
      <img v-if="ops.preview.kind === 'image'" :src="ops.preview.url" :alt="ops.preview.name" class="preview-image" />
      <pre v-else class="preview-text">{{ ops.preview.text }}</pre>
    </div>
    <div v-if="ops.preview.truncated" class="preview-note">文件较大，只显示前 1 MB</div>
  </el-dialog>

  <!-- 属性与权限 -->
  <el-dialog v-model="ops.attr.visible" title="属性与权限" :width="isMobile ? '95%' : '560px'" destroy-on-close append-to-body>
    <div v-loading="ops.attr.loading" class="attr-body">
      <template v-if="ops.attr.info">
        <el-descriptions :column="1" border size="small">
          <el-descriptions-item label="名称">{{ ops.attr.info.name }}</el-descriptions-item>
          <el-descriptions-item label="位置">{{ parentOf(ops.attr.info.path) }}</el-descriptions-item>
          <el-descriptions-item label="类型">{{ KIND_LABEL[ops.attr.info.kind] }}</el-descriptions-item>
          <el-descriptions-item v-if="ops.attr.info.link_target" label="链接到">{{ ops.attr.info.link_target }}</el-descriptions-item>
          <el-descriptions-item label="大小">
            {{ formatFileSize(ops.attr.info.size) }}（{{ ops.attr.info.size.toLocaleString() }} 字节）
            <template v-if="ops.attr.info.kind === 'directory'">
              · {{ ops.attr.info.files }} 个文件、{{ ops.attr.info.dirs }} 个文件夹
              <span v-if="ops.attr.info.partial" class="attr-muted">（文件太多，只统计了一部分）</span>
            </template>
          </el-descriptions-item>
          <el-descriptions-item label="所有者">uid {{ ops.attr.info.uid }} · gid {{ ops.attr.info.gid }}</el-descriptions-item>
          <el-descriptions-item label="修改时间">{{ fmtUnix(ops.attr.info.modified) }}</el-descriptions-item>
          <el-descriptions-item label="访问时间">{{ fmtUnix(ops.attr.info.accessed) }}</el-descriptions-item>
          <el-descriptions-item label="状态改变">{{ fmtUnix(ops.attr.info.changed) }}</el-descriptions-item>
        </el-descriptions>
        <div class="attr-section">权限</div>
        <table class="perm-table">
          <thead><tr><th></th><th>读</th><th>写</th><th>执行</th></tr></thead>
          <tbody>
            <tr v-for="(who, r) in ['所有者', '用户组', '其他人']" :key="who">
              <td class="perm-who">{{ who }}</td>
              <td v-for="c in 3" :key="c"><el-checkbox v-model="ops.attr.bits[r * 3 + c - 1]" @change="ops.bitsToOctal" /></td>
            </tr>
          </tbody>
        </table>
        <div class="perm-row">
          <span class="attr-muted">八进制</span>
          <el-input v-model="ops.attr.octal" size="small" class="perm-octal" maxlength="4" @input="ops.octalToBits" />
          <el-checkbox v-if="ops.attr.info.kind === 'directory'" v-model="ops.attr.recursive">同时应用到里面所有内容</el-checkbox>
        </div>
      </template>
    </div>
    <template #footer>
      <el-button @click="ops.attr.visible = false">关闭</el-button>
      <el-button
          v-if="ops.attr.info && ops.canModify(ops.attr.info)"
          type="primary" :loading="ops.attr.saving" :disabled="!/^[0-7]{3,4}$/.test(ops.attr.octal)" @click="ops.saveMode"
      >应用权限</el-button>
    </template>
  </el-dialog>

  <!-- 压缩 -->
  <el-dialog v-model="ops.zipForm.visible" title="压缩成 zip" :width="isMobile ? '95%' : '520px'" append-to-body>
    <el-form label-width="80px" @submit.prevent>
      <el-form-item label="压缩">
        <span class="hash-name" :title="ops.zipForm.source">{{ ops.zipForm.source.split('/').pop() }}</span>
      </el-form-item>
      <el-form-item label="文件名">
        <el-input v-model="ops.zipForm.name" />
      </el-form-item>
      <el-form-item label="保存到">
        <el-input v-model="ops.zipForm.dir">
          <template v-if="!inPicker" #append><el-button @click="ops.zipForm.picking = true">选择</el-button></template>
        </el-input>
      </el-form-item>
      <el-form-item label="压缩级别">
        <el-radio-group v-model="ops.zipForm.level">
          <el-radio-button value="store">仅打包</el-radio-button>
          <el-radio-button value="fast">快速</el-radio-button>
          <el-radio-button value="normal">标准</el-radio-button>
          <el-radio-button value="best">最小</el-radio-button>
        </el-radio-group>
      </el-form-item>
      <div class="attr-muted">游戏、视频等本来就压缩过的文件用「仅打包」最快，压了也小不了多少</div>
    </el-form>
    <template #footer>
      <el-button @click="ops.zipForm.visible = false">取消</el-button>
      <el-button type="primary" :disabled="!ops.zipForm.name.trim() || !ops.zipForm.dir.trim()" @click="ops.submitZip">开始压缩</el-button>
    </template>
  </el-dialog>
  <FilePickerModal
      v-if="!inPicker"
      v-model="ops.zipForm.picking"
      mode="select-directory"
      select-type="directory"
      title="选择保存位置"
      :initial-path="ops.zipForm.dir"
      @confirm="(p: string) => (ops.zipForm.dir = p)"
  />

  <!-- 解压 -->
  <el-dialog v-model="ops.extractForm.visible" title="解压" :width="isMobile ? '95%' : '520px'" append-to-body>
    <el-form label-width="80px" @submit.prevent>
      <el-form-item label="压缩包">
        <span class="hash-name" :title="ops.extractForm.path">{{ baseName(ops.extractForm.path) }}</span>
      </el-form-item>
      <el-form-item label="解压到">
        <el-input v-model="ops.extractForm.dir">
          <template v-if="!inPicker" #append><el-button @click="ops.extractForm.picking = true">选择</el-button></template>
        </el-input>
      </el-form-item>
      <el-form-item label="文件夹名">
        <el-input v-model="ops.extractForm.folder" />
      </el-form-item>
      <div class="attr-muted">内容解到「解压到」下的这个新文件夹里；已有同名文件或文件夹时自动改成「名字 (2)」，不会覆盖</div>
    </el-form>
    <template #footer>
      <el-button @click="ops.extractForm.visible = false">取消</el-button>
      <el-button type="primary" :disabled="!ops.extractForm.dir.trim() || !ops.extractForm.folder.trim()" @click="ops.submitExtract">开始解压</el-button>
    </template>
  </el-dialog>
  <FilePickerModal
      v-if="!inPicker"
      v-model="ops.extractForm.picking"
      mode="select-directory"
      select-type="directory"
      title="选择解压位置"
      :initial-path="ops.extractForm.dir"
      @confirm="(p: string) => (ops.extractForm.dir = p)"
  />

  <!-- 校验 -->
  <el-dialog v-model="ops.hashView.visible" :title="`${ops.hashView.algo.toUpperCase()} 校验`" :width="isMobile ? '95%' : '520px'" append-to-body @closed="ops.onHashClosed">
    <div class="hash-name" :title="ops.hashView.name">{{ ops.hashView.name }}</div>
    <div v-if="ops.hashView.job?.status === 'done'" class="hash-value">
      <code>{{ ops.hashView.job.result }}</code>
      <el-button type="primary" plain @click="ops.copyText(ops.hashView.job.result || '')">复制</el-button>
    </div>
    <div v-else-if="ops.hashView.job?.status === 'failed'" class="upload-error">{{ ops.hashView.job.error }}</div>
    <template v-else>
      <el-progress :percentage="ops.jobPercent(ops.hashView.job)" />
      <div class="attr-muted hash-hint">大文件要算一会儿，关闭窗口会取消计算</div>
    </template>
  </el-dialog>
</template>

<script setup lang="ts">
import { inject } from 'vue'
import { Scissor, CopyDocument, ArrowDown, Picture, Document, Download } from '@element-plus/icons-vue'
import { formatFileSize } from '@/api/filesystem'
import type { StatInfo } from '@/api/localFiles'
import FilePickerModal from '@/components/FilePicker/FilePickerModal.vue'
import { baseName, type LocalFileOps } from '@/composables/useLocalFileOps'
import { useIsMobile } from '@/utils/responsive'

defineProps<{ ops: LocalFileOps }>()

const isMobile = useIsMobile()
// 已经在文件浏览弹窗里：不再套一层选目录弹窗（两层共用一个 store，会把外层的位置冲掉），路径手动填
const inPicker = inject('inFilePicker', false)

const KIND_LABEL: Record<StatInfo['kind'], string> = { file: '文件', directory: '文件夹', symlink: '符号链接', other: '其他' }

function fmtUnix(sec: number): string {
  return new Date(sec * 1000).toLocaleString('zh-CN')
}

function parentOf(path: string): string {
  const i = path.replace(/[\\/]+$/, '').search(/[\\/][^\\/]*$/)
  return i <= 0 ? '/' : path.slice(0, i)
}
</script>

<style scoped lang="scss">
.task-speed {
  /* 窗口窄时速度文字省略，不能挤出去盖住进度条 */
  flex-shrink: 1;
  min-width: 0;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
  text-align: right;
  font-size: 12px;
  color: var(--el-text-color-secondary);
  font-variant-numeric: tabular-nums;
}

.clipboard-bar {
  display: flex;
  align-items: center;
  gap: 10px;
  margin: 8px 16px 0;
  padding: 8px 12px;
  border-radius: 6px;
  background: var(--el-color-primary-light-9);
  color: var(--el-color-primary);
  font-size: 13px;

  &__text {
    flex: 1;
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
}

.attr-body {
  min-height: 120px;
}

.attr-section {
  margin: 16px 0 8px;
  font-weight: 600;
}

.attr-muted {
  color: var(--el-text-color-secondary);
  font-size: 12px;
}

.perm-table {
  border-collapse: collapse;

  th, td {
    padding: 2px 18px 2px 0;
    text-align: center;
    font-weight: normal;
  }

  .perm-who {
    text-align: left;
    color: var(--el-text-color-regular);
  }
}

.perm-row {
  display: flex;
  align-items: center;
  gap: 10px;
  margin-top: 10px;
}

.perm-octal {
  width: 72px;
}

.hash-name {
  margin-bottom: 12px;
  color: var(--el-text-color-regular);
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.hash-value {
  display: flex;
  align-items: stretch; // 复制按钮和左边的值一样高
  gap: 10px;

  .el-button {
    height: auto;
    padding: 0 18px;
  }

  code {
    flex: 1;
    padding: 8px 10px;
    border-radius: 4px;
    background: var(--el-fill-color-light);
    font-family: ui-monospace, Menlo, monospace;
    word-break: break-all;
  }
}

.hash-hint {
  margin-top: 8px;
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

.task-panel {
  border-bottom: 1px solid #e0e0e0;

  &__head {
    display: flex;
    align-items: center;
    gap: 8px;
    padding: 8px 20px;
    font-size: 13px;
    color: var(--el-text-color-regular);
    cursor: pointer;
    user-select: none;

    &:hover {
      background: var(--el-fill-color-light);
    }
  }

  &__arrow {
    transition: transform 0.2s;

    &.collapsed {
      transform: rotate(-90deg);
    }
  }

  &__toggle {
    margin-left: auto;
    color: var(--el-color-primary);
  }

  &__body {
    max-height: 200px;
    overflow-y: auto;
  }
}

.upload-list {
  padding: 8px 20px;

  .upload-item {
    display: flex;
    align-items: center;
    gap: 12px;
    font-size: 13px;
  }

  /* 名字和速度两边等分，进度条固定 40% 宽，落在一行的中间 */
  .upload-name {
    flex: 1 1 0;
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .upload-progress {
    flex: 0 1 40%;
    min-width: 80px;
  }

  /* 速度、取消、出错信息放一组，和名字等宽，进度条才在正中 */
  .task-tail {
    flex: 1 1 0;
    min-width: 0;
    display: flex;
    align-items: center;
    justify-content: flex-end;
    gap: 12px;
    overflow: hidden;

    .el-button {
      flex-shrink: 0;
    }
  }

  .upload-error {
    color: var(--el-color-danger);
  }
}

/* 手机上一行放不下：名字占第一行，进度条和速度、按钮放第二行 */
.task-panel.is-mobile .upload-list {
  padding: 8px 12px;

  .upload-item {
    flex-wrap: wrap;
    row-gap: 4px;
  }

  .upload-name {
    flex: 1 1 100%;
  }

  .upload-progress {
    flex: 1 1 0;
    min-width: 60px;
  }

  .task-tail {
    flex: 0 1 auto;
    max-width: 60%;
  }
}
</style>
