<script lang="ts">
  let count: number = $state(0)
  const labels: string[] = ['one', 'two', 'three']
</script>

<button onclick={() => count++}>Count {count}</button>
{#if count > 0}
  <ul>
    {#each labels as label}
      <li>{label}</li>
    {/each}
  </ul>
{:else}
  <p>Click to count</p>
{/if}

<style>
  button {
    color: #4675c0;
  }
</style>
