package io.aintegra.camel;

import com.fasterxml.jackson.databind.JsonNode;
import java.io.File;

/** The bundle's manifest.json: per-task configuration the YAML routes refer to by task id. */
public final class Manifest {
    private static volatile Manifest current;
    private final JsonNode doc;
    private Manifest(JsonNode doc) { this.doc = doc; }

    public static void load(File file) throws Exception { current = new Manifest(Bridge.JSON.readTree(file)); }
    public static Manifest get() { return current; }
    public JsonNode config(String task) { return doc.path("tasks").path(task == null ? "" : task).path("config"); }
    public int maxAttempts(String task) { return Math.max(1, doc.path("tasks").path(task == null ? "" : task).path("retry").path("max_attempts").asInt(1)); }
    public long backoffMs(String task) { return doc.path("tasks").path(task == null ? "" : task).path("retry").path("backoff_ms").asLong(200); }
    public long timeoutMs(String task) { return doc.path("tasks").path(task == null ? "" : task).path("timeout_ms").asLong(120_000); }
    public JsonNode mapToProperties(String task) { return doc.path("tasks").path(task == null ? "" : task).path("mapToProperties"); }
    public String env() { return doc.path("env").asText(""); }
    public String workflowId() { JsonNode n = doc.path("workflow_id"); return n.isMissingNode() || n.isNull() ? null : n.asText(); }
}
