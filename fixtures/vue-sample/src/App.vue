<template>
  <main class="welcome">
    <h1>{{ title }}</h1>
    <HelloCard :name="name" />
    <button @click="count++">Visits {{ count }}</button>
  </main>
</template>

<script setup lang="ts">
import { ref } from 'vue'
import HelloCard from './components/HelloCard.vue'

const title: string = 'Tempest framework samples'
const name = 'Vue'
const count = ref<number>(0)
</script>

<style scoped lang="scss">
$accent: #4979c6;

.welcome {
  padding: 2rem;

  button {
    color: $accent;
    border: 1px solid currentColor;
  }
}
</style>
