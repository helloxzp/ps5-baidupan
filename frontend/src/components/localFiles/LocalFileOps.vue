<template>
  <!-- 本地文件操作的界面：剪贴板条、各个弹窗。状态和逻辑在 useLocalFileOps；任务进度在右下角任务按钮（TaskFab） -->
  <!-- 剪贴板 -->
  <div v-if="ops.clipboard" class="clipboard-bar">
    <el-icon class="clipboard-bar__icon">
      <Scissor v-if="ops.clipboard.mode === 'move'" />
      <CopyDocument v-else />
    </el-icon>
    <span class="clipboard-bar__text">已{{ ops.clipboard.mode === 'move' ? '剪切' : '复制' }} {{ ops.clipboardLabel }}，进入目标文件夹后粘贴</span>
    <el-button type="primary" size="small" :disabled="ops.readOnly" @click="ops.paste()">{{ ops.readOnly ? '这里只读' : '粘贴到这里' }}</el-button>
    <el-button size="small" text @click="ops.clipboard = null">取消</el-button>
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
    <el-form label-width="80px" label-position="left" @submit.prevent>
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
  <el-dialog v-model="ops.installForm.visible" title="安装到本机" :width="isMobile ? '95%' : '520px'" append-to-body>
    <el-form label-width="80px" label-position="left" @submit.prevent>
      <el-form-item label="安装包">
        <span class="form-text" :title="ops.installForm.path">{{ ops.installForm.fileName }}</span>
      </el-form-item>
      <el-form-item label="卡片名称">
        <el-input v-model="ops.installForm.name" placeholder="留空则不修改" maxlength="80" clearable />
      </el-form-item>
      <el-form-item label="卡片封面">
        <div class="install-icon">
          <img v-if="ops.installForm.icon" :src="ops.installForm.icon" alt="封面" class="install-icon__img" />
          <el-button size="small" @click="iconInput?.click()">{{ ops.installForm.icon ? '更换' : '选择图片' }}</el-button>
          <el-button v-if="ops.installForm.icon" size="small" text @click="ops.installForm.icon = ''; ops.installForm.iconName = ''">不用封面</el-button>
          <input ref="iconInput" type="file" accept="image/png,image/jpeg" hidden @change="onIconPicked" />
        </div>
      </el-form-item>
      <div class="attr-muted">名称和封面只影响主机下载队列里这张卡片的样子，不改游戏本身；都不填就照常显示。封面建议用 512×512 的 PNG，不超过 1 MB。安装由主机在后台进行，完成前请不要关闭本程序。</div>
    </el-form>
    <template #footer>
      <el-button @click="ops.installForm.visible = false">取消</el-button>
      <el-button type="primary" @click="ops.submitInstall">安装</el-button>
    </template>
  </el-dialog>

  <el-dialog v-model="ops.extractForm.visible" title="解压" :width="isMobile ? '95%' : '520px'" append-to-body>
    <el-form label-width="80px" label-position="left" @submit.prevent>
      <el-form-item label="压缩包">
        <span class="form-text" :title="ops.extractForm.path">{{ baseName(ops.extractForm.path) }}</span>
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
      <el-button
          v-if="/\.(rar|zip)$/i.test(ops.extractForm.path)"
          class="verify-btn"
          @click="ops.extractForm.visible = false; ops.openHash({ path: ops.extractForm.path, name: baseName(ops.extractForm.path) }, 'verify')"
      >验证完整性</el-button>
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
  <el-dialog v-model="ops.hashView.visible" :title="ops.hashView.algo === 'verify' ? '验证完整性' : `${ops.hashView.algo.toUpperCase()} 校验`" :width="isMobile ? '95%' : '520px'" append-to-body @closed="ops.onHashClosed">
    <div class="hash-name" :title="ops.hashView.name">{{ ops.hashView.name }}</div>
    <div v-if="ops.hashView.algo === 'verify' && ops.hashView.job?.status === 'done'" class="verify-result">
        <div class="verify-summary" :class="verify.ok ? 'is-ok' : 'is-bad'">
          <el-icon><CircleCheckFilled v-if="verify.ok" /><WarningFilled v-else /></el-icon>
          <span>{{ verify.summary }}</span>
        </div>
        <ul v-if="verify.items.length" class="verify-list">
          <li v-for="it in verify.items" :key="it.name" :class="`is-${it.status}`">
            <el-icon class="verify-icon">
              <CircleCheckFilled v-if="it.status === 'ok'" /><CircleCloseFilled v-else-if="it.status === 'bad'" /><RemoveFilled v-else />
            </el-icon>
            <span class="verify-name" :title="it.name">{{ it.name }}</span>
            <span v-if="it.note" class="verify-note">{{ it.note }}</span>
          </li>
        </ul>
    </div>
    <div v-else-if="ops.hashView.job?.status === 'done'" class="hash-value">
      <code>{{ ops.hashView.job.result }}</code>
      <el-button type="primary" plain @click="ops.copyText(ops.hashView.job.result || '')">复制</el-button>
    </div>
    <div v-else-if="ops.hashView.job?.status === 'failed'" class="upload-error">{{ ops.hashView.job.error }}</div>
    <template v-else>
      <el-progress :percentage="ops.jobPercent(ops.hashView.job)" />
      <div class="attr-muted hash-hint">{{ ops.hashView.algo === 'verify' ? '逐个分卷读一遍核对校验值，4 GB 大约 1 分钟；' : '大文件要算一会儿，' }}关闭窗口会取消</div>
    </template>
  </el-dialog>
</template>

<script setup lang="ts">
import { computed, inject, ref } from 'vue'
import { Scissor, CopyDocument, Picture, Document, Download, CircleCheckFilled, CircleCloseFilled, RemoveFilled, WarningFilled } from '@element-plus/icons-vue'
import { formatFileSize } from '@/api/filesystem'
import type { StatInfo } from '@/api/localFiles'
import FilePickerModal from '@/components/FilePicker/FilePickerModal.vue'
import { baseName, type LocalFileOps } from '@/composables/useLocalFileOps'
import { useIsMobile } from '@/utils/responsive'

const props = defineProps<{ ops: LocalFileOps }>()

const isMobile = useIsMobile()

// 安装 pkg 弹窗里选封面图片
const iconInput = ref<HTMLInputElement>()
function onIconPicked(e: Event) {
  const input = e.target as HTMLInputElement
  const file = input.files?.[0]
  if (file) props.ops.pickInstallIcon(file)
  input.value = '' // 同一张图再选一次也触发
}
// 已经在文件浏览弹窗里：不再套一层选目录弹窗（两层共用一个 store，会把外层的位置冲掉），路径手动填
const inPicker = inject('inFilePicker', false)

interface VerifyResult { ok: boolean; summary: string; items: { name: string; status: 'ok' | 'bad' | 'unchecked'; note: string }[] }
/** 后端验证结果是 JSON；万一不是（旧版本）就整段当一句话显示 */
function parseVerify(text: string | null): VerifyResult {
  try {
    return JSON.parse(text || '')
  } catch {
    return { ok: true, summary: text || '', items: [] }
  }
}

const verify = computed(() => parseVerify(props.ops.hashView.job?.result ?? null))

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
.install-icon {
  display: flex;
  align-items: center;
  gap: 8px;
}
.install-icon__img {
  width: 64px;
  height: 64px;
  object-fit: cover;
  border-radius: 8px;
  border: 1px solid var(--el-border-color-lighter);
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

/* 表单里只显示文字的一行（安装包、压缩包）：不带边距，和输入框行间隔一致 */
.form-text {
  min-width: 0;
  color: var(--el-text-color-regular);
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.hash-name {
  margin-bottom: 12px;
  color: var(--el-text-color-regular);
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.verify-summary {
  display: flex;
  align-items: center;
  gap: 8px;
  padding: 10px 12px;
  border-radius: var(--el-border-radius-base);
  font-size: 14px;

  .el-icon {
    font-size: 18px;
    flex-shrink: 0;
  }

  &.is-ok {
    color: var(--el-color-success);
    background: var(--el-color-success-light-9);
  }

  &.is-bad {
    color: var(--el-color-danger);
    background: var(--el-color-danger-light-9);
  }
}

.verify-list {
  margin: 12px 0 0;
  padding: 0;
  list-style: none;
  max-height: 45vh;
  overflow: auto;
  border: 1px solid var(--el-border-color-lighter);
  border-radius: var(--el-border-radius-base);

  li {
    display: flex;
    align-items: center;
    gap: 8px;
    padding: 8px 12px;
    font-size: 13px;

    & + li {
      border-top: 1px solid var(--el-border-color-lighter);
    }
  }

  .verify-icon {
    font-size: 16px;
    flex-shrink: 0;
  }

  .is-ok .verify-icon {
    color: var(--el-color-success);
  }

  .is-bad {
    background: var(--el-color-danger-light-9);

    .verify-icon,
    .verify-note {
      color: var(--el-color-danger);
    }
  }

  .is-unchecked .verify-icon {
    color: var(--el-text-color-placeholder);
  }

  .verify-name {
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .verify-note {
    margin-left: auto;
    padding-left: 12px;
    flex-shrink: 0;
    max-width: 60%;
    color: var(--el-text-color-secondary);
    font-size: 12px;
    text-align: right;
  }
}

// 放在底部最左边，和取消 / 开始解压分开
.verify-btn {
  float: left;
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

</style>
