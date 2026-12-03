<template>
  <p class="greeting">Hello, {{ name }}!</p>
</template>

<script>
export default {
  props: { name: String },
}
</script>

<style lang="less">
@ink: #363c47;

.greeting {
  color: @ink;
}
</style>
