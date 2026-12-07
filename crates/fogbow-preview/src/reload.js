const reload = new EventSource("/__fogbow/reload");
reload.onmessage = () => location.reload();
