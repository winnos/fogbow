<script lang="ts">
  let { data }: { data: { slug: string } } = $props()
</script>

<h1>{data.slug}</h1>
