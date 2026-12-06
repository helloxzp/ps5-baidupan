<template>
  <span
      class="vip-avatar"
      :class="`vip-avatar--${tier}`"
      :style="{ '--vip-badge-font': badgeFont }">
    <el-avatar :src="src || ''" :size="size">
      <slot>
        <el-icon><UserFilled /></el-icon>
      </slot>
    </el-avatar>
    <span v-if="showLevel && label" class="vip-avatar__badge">{{ label }}</span>
  </span>
</template>

<script setup lang="ts">
/**
 * 带会员圆环的头像
 *
 * 圆环颜色：普通用户白色 / VIP 黄色 / SVIP 紫色；头像正下方小字显示具体等级（如 SVIP5）。
 * 默认插槽为头像加载失败时的占位内容。
 */
import { computed } from 'vue'
import { UserFilled } from '@element-plus/icons-vue'
import { vipLabel } from '@/utils/vip'

const props = withDefaults(defineProps<{
  src?: string | null
  size?: number
  vipType?: number | null
  vipLevel?: number | null
  /** 是否显示头像下方的等级小字 */
  showLevel?: boolean
}>(), {
  src: '',
  size: 32,
  vipType: 0,
  vipLevel: null,
  showLevel: true,
})

const tier = computed(() => (props.vipType === 2 ? 'svip' : props.vipType === 1 ? 'vip' : 'normal'))
const label = computed(() => vipLabel(props.vipType, props.vipLevel))
const badgeFont = computed(() => `${Math.max(8, Math.round(props.size * 0.26))}px`)
</script>

<style scoped lang="scss">
/* 圆环画在头像自身上（box-shadow 跟着圆角走，始终是正圆），外边距给圆环留位置 */
.vip-avatar {
  --vip-ring: #ffffff;
  position: relative;
  display: inline-block;
  flex: 0 0 auto;
  margin: 2px;
  line-height: 0;
  vertical-align: middle;
}

.vip-avatar :deep(.el-avatar) {
  display: flex;
  box-shadow: 0 0 0 2px var(--vip-ring);
}

/* 白环在浅色背景上不可见，外侧补一圈浅描边 */
.vip-avatar--normal :deep(.el-avatar) {
  box-shadow: 0 0 0 2px var(--vip-ring), 0 0 0 3px var(--el-border-color);
}

.vip-avatar--vip {
  --vip-ring: #f5a623;
}

.vip-avatar--svip {
  --vip-ring: #8b5cf6;
}

/* 等级在头像正下方居中，压在圆环上（整个挂在下面会被表格单元格裁掉） */
.vip-avatar__badge {
  position: absolute;
  left: 50%;
  bottom: 0;
  transform: translate(-50%, 50%);
  padding: 1px 3px;
  border: 1px solid #ffffff;
  border-radius: 6px;
  background: var(--vip-ring);
  color: #ffffff;
  font-size: var(--vip-badge-font);
  font-weight: 700;
  line-height: 1;
  white-space: nowrap;
  pointer-events: none;
}
</style>
