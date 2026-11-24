const reload = new EventSource("/__tempest/reload");
reload.onmessage = () => location.reload();
