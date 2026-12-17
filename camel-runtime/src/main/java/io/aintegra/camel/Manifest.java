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
    public String workflowId() { JsonNode n = doc.path("workflow_id"); return n.isMissingNode() || n.isNull() ? null : n.asText(); }
}
