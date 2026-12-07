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
      <el-breadcrumb separator="/" :class="{ 'path-expanded': pathExpanded }">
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
      <div v-if="!isMobile" class="toolbar-buttons">
        <el-tag v-if="readOnlyHere" type="info" class="readonly-tag">系统目录 · 只读</el-tag>
        <template v-if="selectedFiles.length > 0">
          <el-button v-if="!readOnlyHere" type="warning" @click="setClipboard('move', selectedFiles)">
            <el-icon><Scissor /></el-icon>
            剪切
          </el-button>
          <el-button type="warning" @click="setClipboard('copy', selectedFiles)">
            <el-icon><CopyDocument /></el-icon>
            复制
          </el-button>
          <el-button
              v-if="!readOnlyHere"
              type="danger"
              :loading="batchDeleting"
              @click="handleBatchDelete"
          >
            <el-icon><Delete /></el-icon>
            删除 ({{ selectedFiles.length }})
          </el-button>
        </template>
        <el-button v-if="!readOnlyHere" type="primary" @click="handleMkdir">
          <el-icon><FolderAdd /></el-icon>
          新建文件夹
        </el-button>
        <el-button v-if="!readOnlyHere" type="success" @click="fileInputRef?.click()">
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
        <el-button v-if="!readOnlyHere" type="primary" circle @click="handleMkdir">
          <el-icon><FolderAdd /></el-icon>
        </el-button>
        <el-button v-if="!readOnlyHere" type="success" circle @click="fileInputRef?.click()">
          <el-icon><Upload /></el-icon>
        </el-button>
        <el-button type="primary" circle @click="refreshFileList">
          <el-icon><Refresh /></el-icon>
        </el-button>
      </div>
    </div>

    <input ref="fileInputRef" type="file" multiple hidden @change="handleFilePicked" />

    <!-- 剪贴板 -->
    <div v-if="clipboard" class="clipboard-bar">
      <el-icon class="clipboard-bar__icon">
        <Scissor v-if="clipboard.mode === 'move'" />
        <CopyDocument v-else />
      </el-icon>
      <span class="clipboard-bar__text">已{{ clipboard.mode === 'move' ? '剪切' : '复制' }} {{ clipboardLabel }}，进入目标文件夹后粘贴</span>
      <el-button type="primary" size="small" :disabled="readOnlyHere" @click="handlePaste">{{ readOnlyHere ? '这里只读' : '粘贴到这里' }}</el-button>
      <el-button size="small" text @click="clipboard = null">取消</el-button>
    </div>

    <!-- 任务列表（上传 / 复制移动 / 解压 / 安装）：两个以上时默认折叠，只显示一个（优先进行中的），点标题展开 -->
    <div v-if="taskCount > 0" class="task-panel">
      <div v-if="taskCount > 1" class="task-panel__head" @click="toggleTasks">
        <el-icon :class="['task-panel__arrow', { collapsed: tasksCollapsed }]"><ArrowDown /></el-icon>
        <span>{{ taskCount }} 个任务<template v-if="runningCount">，{{ runningCount }} 个进行中</template></span>
        <span class="task-panel__toggle">{{ tasksCollapsed ? '展开' : '收起' }}</span>
      </div>
      <div class="task-panel__body">
      <!-- 上传进度 -->
      <div v-if="uploads.length > 0" v-show="!showOneTask || oneTaskKey.startsWith('up')" class="upload-list">
        <div v-for="u in uploads" v-show="!showOneTask || oneTaskKey === `up${u.id}`" :key="u.id" class="upload-item">
          <span class="upload-name">{{ u.name }}</span>
          <el-progress
              :percentage="u.size ? Math.floor((u.loaded / u.size) * 100) : 100"
              :status="u.error ? 'exception' : u.done ? 'success' : undefined"
              :show-text="!u.done"
              :stroke-width="6"
              class="upload-progress"
          />
          <div class="task-tail">
            <el-button v-if="u.done" size="small" type="success" @click="uploads = uploads.filter(x => x !== u)">完成</el-button>
            <span v-if="!u.done && !u.error" class="task-speed">{{ speedText(`up${u.id}`, u.loaded, u.size) }}</span>
            <span v-if="u.error" class="upload-error">{{ u.error }}</span>
          </div>
        </div>
      </div>

      <!-- 复制 / 移动进度 -->
      <div v-if="pasteJobs.length > 0" v-show="!showOneTask || oneTaskKey.startsWith('op')" class="upload-list">
        <div v-for="j in pasteJobs" v-show="!showOneTask || oneTaskKey === `op${j.id}`" :key="j.id" class="upload-item">
          <span class="upload-name">{{ JOB_VERB[j.kind] }} {{ j.title }}</span>
          <el-progress
              :percentage="jobPercent(j)"
              :status="j.status === 'failed' ? 'exception' : j.status === 'done' ? 'success' : undefined"
              :show-text="j.status !== 'done'"
              :stroke-width="6"
              class="upload-progress"
          />
          <div class="task-tail">
            <el-button v-if="j.status === 'done'" size="small" type="success" @click="dismissed.add(j.id)">完成</el-button>
            <span v-if="j.status === 'running'" class="task-speed">{{ speedText(j.id, j.done_bytes, j.total_bytes) }}</span>
            <el-button v-if="j.status === 'running'" size="small" type="danger" @click="cancelFileJob(j.id)">取消</el-button>
            <span v-if="j.error" class="upload-error">{{ j.error }}</span>
          </div>
        </div>
      </div>

      <!-- 解压进度 -->
      <div v-if="extractJobs.length > 0" v-show="!showOneTask || oneTaskKey.startsWith('ex')" class="upload-list">
        <div v-for="j in extractJobs" v-show="!showOneTask || oneTaskKey === `ex${j.id}`" :key="j.id" class="upload-item">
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
              <span class="task-speed">{{ speedText(j.id, j.done_bytes, j.total_bytes) }}</span>
              <el-button size="small" type="danger" @click="handleExtract({ path: j.archive, name: baseName(j.archive) } as FileEntry)">取消</el-button>
            </template>
            <el-button v-else-if="j.status === 'done'" size="small" type="success" @click="dropFinished(j.id)">完成</el-button>
            <template v-else>
              <span class="upload-error">{{ j.error || '解压失败' }}</span>
              <el-button size="small" @click="dropFinished(j.id)">关闭</el-button>
            </template>
          </div>
        </div>
      </div>

      <!-- 安装进度（主机后台安装，这里只显示） -->
      <div v-if="shownInstalls.length > 0" v-show="!showOneTask || oneTaskKey.startsWith('in')" class="upload-list">
        <div v-for="j in shownInstalls" v-show="!showOneTask || oneTaskKey === `in${j.id}`" :key="j.id" class="upload-item">
          <span class="upload-name" :title="j.name">安装 {{ j.name }}</span>
          <el-progress
              :percentage="j.status === 'done' ? 100 : j.total_bytes > 0 ? Math.floor((j.done_bytes / j.total_bytes) * 100) : 0"
              :status="j.status === 'failed' ? 'exception' : j.status === 'done' ? 'success' : undefined"
              :show-text="j.status !== 'done'"
              :stroke-width="6"
              class="upload-progress"
          />
          <div class="task-tail">
            <el-button v-if="j.status === 'done'" size="small" type="success" @click="dismissed.add(j.id)">完成</el-button>
            <span v-if="j.status === 'running'" class="task-speed">{{ [stageText(j.stage), speedText(j.id, j.done_bytes, j.total_bytes)].filter(Boolean).join(' · ') }}</span>
            <span v-else-if="j.status === 'untracked'" class="task-speed">已交给主机，进度看主机通知</span>
            <span v-if="j.error" class="upload-error">{{ j.error }}</span>
          </div>
        </div>
      </div>
      </div>
    </div>
    <!-- 文件列表 -->
    <!-- 加载遮罩盖整个列表区域（同网盘管理），转圈在页面中间而不是贴着表头 -->
    <div
        class="file-list"
        v-loading="loading"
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
              <el-button v-if="row.entryType === 'file'" type="primary" size="small" @click.stop="downloadLocalFile(row.path)">下载</el-button>
              <el-button v-if="canModify(row)" type="danger" size="small" @click.stop="confirmDelete([row])">删除</el-button>
              <el-dropdown trigger="click" @command="(cmd: string) => handleCardCommand(cmd, row)">
                <el-button size="small" @click.stop>更多<el-icon class="el-icon--right"><ArrowDown /></el-icon></el-button>
                <template #dropdown>
                  <el-dropdown-menu>
                    <el-dropdown-item v-if="canModify(row)" command="rename">重命名</el-dropdown-item>
                    <el-dropdown-item v-if="canModify(row)" command="cut">剪切</el-dropdown-item>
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
                  <el-dropdown-item v-if="canModify(item)" command="rename">重命名</el-dropdown-item>
                  <el-dropdown-item v-if="canModify(item)" command="cut">剪切</el-dropdown-item>
                  <el-dropdown-item command="copy">复制</el-dropdown-item>
                  <el-dropdown-item command="zip">压缩</el-dropdown-item>
                  <el-dropdown-item command="props">属性与权限</el-dropdown-item>
                  <el-dropdown-item v-if="item.entryType === 'file'" command="md5">MD5 校验</el-dropdown-item>
                  <el-dropdown-item v-if="item.entryType === 'file'" command="crc32">CRC32 校验</el-dropdown-item>
                  <el-dropdown-item v-if="canModify(item)" command="delete" divided>删除</el-dropdown-item>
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

    <!-- 属性与权限 -->
    <el-dialog v-model="attr.visible" title="属性与权限" :width="isMobile ? '95%' : '560px'" destroy-on-close>
      <div v-loading="attr.loading" class="attr-body">
        <template v-if="attr.info">
          <el-descriptions :column="1" border size="small">
            <el-descriptions-item label="名称">{{ attr.info.name }}</el-descriptions-item>
            <el-descriptions-item label="位置">{{ parentOf(attr.info.path) }}</el-descriptions-item>
            <el-descriptions-item label="类型">{{ KIND_LABEL[attr.info.kind] }}</el-descriptions-item>
            <el-descriptions-item v-if="attr.info.link_target" label="链接到">{{ attr.info.link_target }}</el-descriptions-item>
            <el-descriptions-item label="大小">
              {{ formatFileSize(attr.info.size) }}（{{ attr.info.size.toLocaleString() }} 字节）
              <template v-if="attr.info.kind === 'directory'">
                · {{ attr.info.files }} 个文件、{{ attr.info.dirs }} 个文件夹
                <span v-if="attr.info.partial" class="attr-muted">（文件太多，只统计了一部分）</span>
              </template>
            </el-descriptions-item>
            <el-descriptions-item label="所有者">uid {{ attr.info.uid }} · gid {{ attr.info.gid }}</el-descriptions-item>
            <el-descriptions-item label="修改时间">{{ fmtUnix(attr.info.modified) }}</el-descriptions-item>
            <el-descriptions-item label="访问时间">{{ fmtUnix(attr.info.accessed) }}</el-descriptions-item>
            <el-descriptions-item label="状态改变">{{ fmtUnix(attr.info.changed) }}</el-descriptions-item>
          </el-descriptions>
          <div class="attr-section">权限</div>
          <table class="perm-table">
            <thead><tr><th></th><th>读</th><th>写</th><th>执行</th></tr></thead>
            <tbody>
              <tr v-for="(who, r) in ['所有者', '用户组', '其他人']" :key="who">
                <td class="perm-who">{{ who }}</td>
                <td v-for="c in 3" :key="c"><el-checkbox v-model="attr.bits[r * 3 + c - 1]" @change="bitsToOctal" /></td>
              </tr>
            </tbody>
          </table>
          <div class="perm-row">
            <span class="attr-muted">八进制</span>
            <el-input v-model="attr.octal" size="small" class="perm-octal" maxlength="4" @input="octalToBits" />
            <el-checkbox v-if="attr.info.kind === 'directory'" v-model="attr.recursive">同时应用到里面所有内容</el-checkbox>
          </div>
        </template>
      </div>
      <template #footer>
        <el-button @click="attr.visible = false">关闭</el-button>
        <el-button
            v-if="attr.info && (mode !== 'all' || inUserArea(attr.info.path, true))"
            type="primary" :loading="attr.saving" :disabled="!/^[0-7]{3,4}$/.test(attr.octal)" @click="saveMode"
        >应用权限</el-button>
      </template>
    </el-dialog>

    <!-- 压缩 -->
    <el-dialog v-model="zipForm.visible" title="压缩成 zip" :width="isMobile ? '95%' : '520px'">
      <el-form label-width="80px" @submit.prevent>
        <el-form-item label="压缩">
          <span class="hash-name" :title="zipForm.source">{{ zipForm.source.split('/').pop() }}</span>
        </el-form-item>
        <el-form-item label="文件名">
          <el-input v-model="zipForm.name" />
        </el-form-item>
        <el-form-item label="保存到">
          <el-input v-model="zipForm.dir">
            <template #append><el-button @click="zipForm.picking = true">选择</el-button></template>
          </el-input>
        </el-form-item>
        <el-form-item label="压缩级别">
          <el-radio-group v-model="zipForm.level">
            <el-radio-button value="store">仅打包</el-radio-button>
            <el-radio-button value="fast">快速</el-radio-button>
            <el-radio-button value="normal">标准</el-radio-button>
            <el-radio-button value="best">最小</el-radio-button>
          </el-radio-group>
        </el-form-item>
        <div class="attr-muted">游戏、视频等本来就压缩过的文件用「仅打包」最快，压了也小不了多少</div>
      </el-form>
      <template #footer>
        <el-button @click="zipForm.visible = false">取消</el-button>
        <el-button type="primary" :disabled="!zipForm.name.trim() || !zipForm.dir.trim()" @click="submitZip">开始压缩</el-button>
      </template>
    </el-dialog>
    <FilePickerModal
        v-model="zipForm.picking"
        mode="select-directory"
        select-type="directory"
        title="选择保存位置"
        :initial-path="zipForm.dir"
        @confirm="(p: string) => (zipForm.dir = p)"
    />

    <!-- 解压 -->
    <el-dialog v-model="extractForm.visible" title="解压" :width="isMobile ? '95%' : '520px'">
      <el-form label-width="80px" @submit.prevent>
        <el-form-item label="压缩包">
          <span class="hash-name" :title="extractForm.path">{{ baseName(extractForm.path) }}</span>
        </el-form-item>
        <el-form-item label="解压到">
          <el-input v-model="extractForm.dir">
            <template #append><el-button @click="extractForm.picking = true">选择</el-button></template>
          </el-input>
        </el-form-item>
        <el-form-item label="文件夹名">
          <el-input v-model="extractForm.folder" />
        </el-form-item>
        <div class="attr-muted">内容解到「解压到」下的这个新文件夹里；已有同名文件或文件夹时自动改成「名字 (2)」，不会覆盖</div>
      </el-form>
      <template #footer>
        <el-button @click="extractForm.visible = false">取消</el-button>
        <el-button type="primary" :disabled="!extractForm.dir.trim() || !extractForm.folder.trim()" @click="submitExtract">开始解压</el-button>
      </template>
    </el-dialog>
    <FilePickerModal
        v-model="extractForm.picking"
        mode="select-directory"
        select-type="directory"
        title="选择解压位置"
        :initial-path="extractForm.dir"
        @confirm="(p: string) => (extractForm.dir = p)"
    />

    <!-- 校验 -->
    <el-dialog v-model="hashView.visible" :title="`${hashView.algo.toUpperCase()} 校验`" :width="isMobile ? '95%' : '520px'" @closed="onHashClosed">
      <div class="hash-name" :title="hashView.name">{{ hashView.name }}</div>
      <div v-if="hashView.job?.status === 'done'" class="hash-value">
        <code>{{ hashView.job.result }}</code>
        <el-button type="primary" plain @click="copyText(hashView.job.result || '')">复制</el-button>
      </div>
      <div v-else-if="hashView.job?.status === 'failed'" class="upload-error">{{ hashView.job.error }}</div>
      <template v-else>
        <el-progress :percentage="jobPercent(hashView.job)" />
        <div class="attr-muted hash-hint">大文件要算一会儿，关闭窗口会取消计算</div>
      </template>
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
        <el-button size="small" @click="setClipboard('move', selectedFiles)">剪切</el-button>
        <el-button size="small" @click="setClipboard('copy', selectedFiles)">复制</el-button>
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
import { ref, reactive, onMounted, onUnmounted, computed, watch } from 'vue'
import { useRoute, useRouter } from 'vue-router'
import { ElMessage, ElMessageBox } from 'element-plus'
import {
  listLocalFiles, deleteLocalFiles, isArchiveName, isPkgName, installPkg, listPkgJobs, uploadLocalFile, downloadLocalFile, renameLocalFile, localFileUrl, startExtract, listArchiveJobs, cancelArchiveJob, startZip,
  setScopeAll, listVolumes, mkdirLocal, statLocal, chmodLocal, startHash, startPaste, listFileJobs, cancelFileJob,
  type ArchiveJob, type Volume, type FileEntry, type SortField, type SortOrder, type StatInfo, type FileJob, type PkgInstallJob, type ZipLevel,
} from '@/api/localFiles'
import { formatFileSize, formatTime } from '@/api/filesystem'
import FilePickerModal from '@/components/FilePicker/FilePickerModal.vue'
import { formatETA } from '@/utils/backupStatus'
import { useIsMobile } from '@/utils/responsive'

const isMobile = useIsMobile()

const loading = ref(false)
const loadingMore = ref(false)
const fileList = ref<FileEntry[]>([])
const currentPath = ref('')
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

// 本地路径的分隔符随系统而定：Windows 是 \，类 Unix 是 /，两种都要能拆
const PATH_SEPARATOR_RE = /[\\/]/

// ===== 下载目录 / 系统目录（整个文件系统），各自记住上次的位置 =====
type Mode = 'downloads' | 'all'
const route = useRoute()
const router = useRouter()
// 地址栏 ?mode=&dir= 优先（刷新页面原样恢复），没有再用上次记住的
const urlMode = route.query.mode === 'all' || route.query.mode === 'downloads' ? route.query.mode : null
const mode = ref<Mode>(urlMode ?? (localStorage.getItem('localFiles.mode') === 'all' ? 'all' : 'downloads'))
setScopeAll(mode.value === 'all')
const savedPathKey = () => `localFiles.path.${mode.value}`

const parentPath = computed(() => {
  if (!currentPath.value || currentPath.value === rootPath.value) return ''
  const trimmed = currentPath.value.replace(/[\\/]+$/, '')
  const i = trimmed.search(/[\\/][^\\/]*$/)
  return i <= 0 ? rootPath.value : trimmed.slice(0, i)
})

// 系统目录模式下只有 /data、/user、/mnt/usbN、/mnt/extN 里能改动（同后端 writable）
function inUserArea(path: string, strict: boolean): boolean {
  const parts = path.split('/').filter(Boolean)
  let rootLen = 0
  if (parts[0] === 'data' || parts[0] === 'user') rootLen = 1
  else if (parts[0] === 'mnt' && /^(usb|ext)\d+$/.test(parts[1] ?? '')) rootLen = 2
  else return false
  return strict ? parts.length > rootLen : parts.length >= rootLen
}
const readOnlyHere = computed(() => mode.value === 'all' && !inUserArea(currentPath.value, false))
const canModify = (row: FileEntry) => mode.value !== 'all' || inUserArea(row.path, true)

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
  if (!rootPath.value) await loadFiles('')
  if (saved && saved !== currentPath.value) await loadFiles(saved, false, true)
}

// ===== 系统目录下的磁盘下拉 =====
const volumeMenuRef = ref<{ handleOpen: () => void }>()
const volumes = ref<Volume[]>([])
const volumesError = ref('')
function onAllModeClick() {
  if (mode.value !== 'all') return // 第一次点是切换模式，不弹
  volumeMenuRef.value?.handleOpen()
  volumesError.value = ''
  listVolumes()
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
  setScopeAll(m === 'all')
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
                const busy = Object.values(extracting).length > 0 ? '（正在解压的文件夹 / 压缩包要先取消解压）' : ''
                ElMessage.warning(`成功删除 ${result.deleted_count} 个，失败 ${result.failed_paths.length} 个${busy}`)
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
const taskCount = computed(() => uploads.value.length + pasteJobs.value.length + extractJobs.value.length + shownInstalls.value.length)
const runningCount = computed(() =>
  uploads.value.filter(u => !u.done && !u.error).length +
  pasteJobs.value.filter(j => j.status === 'running').length +
  extractJobs.value.length +
  installJobs.value.filter(j => j.status === 'running').length)

// pkg 安装进度：有进行中的就每 2 秒问一次（后端每次查系统的安装状态）
const installJobs = ref<PkgInstallJob[]>([])
const shownInstalls = computed(() => installJobs.value.filter(j => !dismissed.has(j.id)))
let installTimer: ReturnType<typeof setInterval> | undefined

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
const baseName = (p: string) => p.split(PATH_SEPARATOR_RE).pop() || p

// 解压弹窗：默认解到压缩包所在目录、和压缩包同名的文件夹；当前目录里已有同名的先在界面上避开（后端也会再避一次）
// 文件夹大小：点「计算」才统计（大文件夹要遍历很久），结果按路径记住，切目录回来还在
const dirSizes = reactive<Record<string, string>>({})
function dirSizeText(path: string): string {
  return dirSizes[path] ?? '计算'
}
async function calcDirSize(path: string) {
  if (dirSizes[path] && dirSizes[path] !== '失败') return
  dirSizes[path] = '计算中…'
  try {
    const info = await statLocal(path)
    // 文件太多时后端只统计一部分，显示成「≥ 大小」
    dirSizes[path] = `${info.partial ? '≥ ' : ''}${formatFileSize(info.size)}`
  } catch {
    dirSizes[path] = '失败'
  }
}

const extractForm = reactive({ visible: false, picking: false, path: '', dir: '', folder: '' })
// 每个压缩包这次选的位置，要密码重试时沿用
const extractTargets: Record<string, { dir: string; folder: string }> = {}

function defaultFolderName(name: string): string {
  let stem = name.replace(/\.(7z\.001|zip|7z|rar)$/i, '').replace(/\.part\d+$/i, '').trim()
  if (!stem) stem = '解压'
  const taken = new Set(fileList.value.map(f => f.name))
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

async function handleExtract(row: FileEntry) {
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
  const dir = row.path.replace(/\/[^/]*$/, '') || '/'
  Object.assign(extractForm, { visible: true, path: row.path, dir, folder: defaultFolderName(row.name) })
}

async function startExtractJob(path: string, password: string | undefined, target?: { dir: string; folder: string }) {
  try {
    const id = await startExtract(path, password, target?.dir, target?.folder)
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
  const name = path.split(PATH_SEPARATOR_RE).pop() || path
  if (job.status === 'done') {
    ElMessage.success(`已解压到 ${job.dest?.split(PATH_SEPARATOR_RE).pop()}`)
    finishedExtracts.value.push(job)
    setTimeout(() => dropFinished(job.id), 3000)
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
      await startExtractJob(path, value, extractTargets[path])
    } catch { /* 不解压了 */ }
  } else {
    ElMessage.error(job.error || '解压失败')
    finishedExtracts.value.push(job)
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
  if (readOnlyHere.value) {
    ElMessage.warning('系统目录只读，不能上传到这里')
    return
  }
  const dir = currentPath.value || rootPath.value
  for (const file of files) {
    const item = reactive<UploadItem>({ id: ++uploadSeq, name: file.name, size: file.size, loaded: 0, done: false, error: '' })
    uploads.value.push(item)
    uploadChain = uploadChain.then(async () => {
      try {
        await uploadLocalFile(dir, file, loaded => { item.loaded = loaded; sampleSpeed({ id: `up${item.id}`, done_bytes: loaded }) })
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
  labels.push('删除', '更多  ')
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
  else if (cmd === 'cut') setClipboard('move', [item])
  else if (cmd === 'copy') setClipboard('copy', [item])
  else if (cmd === 'zip') openZip(item)
  else if (cmd === 'props') openAttr(item)
  else if (cmd === 'md5' || cmd === 'crc32') openHash(item, cmd)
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
    watchInstalls()
  } catch (error: any) {
    ElMessage.error({ message: error.message || '安装失败', duration: 8000 })
  } finally {
    installing.value = ''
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

// ===== 新建文件夹 =====
async function handleMkdir() {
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
    await mkdirLocal(currentPath.value || rootPath.value, value.trim())
    refreshFileList()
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

async function handlePaste() {
  const c = clipboard.value
  if (!c) return
  try {
    const id = await startPaste(c.items.map(i => i.path), currentPath.value || rootPath.value, c.mode)
    trackJob(id, c.mode, c.items.length === 1 ? c.items[0].name : `${c.items.length} 项`)
    if (c.mode === 'move') clipboard.value = null
  } catch (error: any) {
    ElMessage.error(error.message || '粘贴失败')
  }
}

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
    refreshFileList()
  }
  // 成功 / 取消的过几秒从列表消失，失败的留着看原因
  if (j.status !== 'failed') setTimeout(() => { opJobs.value = opJobs.value.filter(x => x !== j) }, 3000)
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
    const id = await startZip(zipForm.source, dest, zipForm.level)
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
    const id = await startHash(row.path, algo)
    Object.assign(hashView, { visible: true, algo, name: row.name, job: trackJob(id, algo, row.name) })
  } catch (error: any) {
    ElMessage.error(error.message || '校验失败')
  }
}

function onHashClosed() {
  if (hashView.job?.status === 'running') cancelFileJob(hashView.job.id)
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
const KIND_LABEL: Record<StatInfo['kind'], string> = { file: '文件', directory: '文件夹', symlink: '符号链接', other: '其他' }
const attr = reactive({ visible: false, loading: false, saving: false, info: null as StatInfo | null, bits: [] as boolean[], special: 0, octal: '', recursive: false })

function fmtUnix(sec: number): string {
  return new Date(sec * 1000).toLocaleString('zh-CN')
}

function parentOf(path: string): string {
  const i = path.replace(/[\\/]+$/, '').search(/[\\/][^\\/]*$/)
  return i <= 0 ? '/' : path.slice(0, i)
}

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
    attr.info = await statLocal(path)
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
  attr.saving = true
  try {
    ElMessage.success(await chmodLocal(attr.info.path, attr.octal, attr.recursive))
    await loadAttr(attr.info.path)
  } catch (error: any) {
    ElMessage.error(error.message || '修改权限失败')
  } finally {
    attr.saving = false
  }
}

onMounted(() => {
  openSavedPath(true)
  resumeRunningJobs()
  watchInstalls()
})

onUnmounted(() => {
  clearInterval(pollTimer)
  clearInterval(opTimer)
  clearInterval(installTimer)
})
</script>

<script lang="ts">
export { Folder, FolderOpened, Document, Refresh, Loading, Delete, Upload, MoreFilled, Picture, Download, Back, FolderAdd, Scissor, CopyDocument, ArrowDown } from '@element-plus/icons-vue'
</script>

<style scoped lang="scss">
.nav-left {
  display: flex;
  align-items: center;
  gap: 10px;
  min-width: 0;
  flex: 1 1 320px;
  overflow: hidden;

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

/* 和旁边的按钮一样高、一样大的字 */
.readonly-tag {
  margin-right: 4px;
  height: 28px;
  font-size: 13px;
}

.up-hint {
  margin-left: 8px;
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
  padding: 12px 20px 20px; // 表头离工具栏近一些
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
  /* 手机上一行放不下：名字占第一行，进度条和速度、按钮放第二行 */
  .upload-list {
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
