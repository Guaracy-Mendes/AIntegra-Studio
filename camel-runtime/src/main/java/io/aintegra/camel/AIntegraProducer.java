package io.aintegra.camel;

import com.fasterxml.jackson.databind.JsonNode;
import com.fasterxml.jackson.databind.node.ObjectNode;
import java.util.ArrayList;
import java.util.List;
import org.apache.camel.Exchange;
import org.apache.camel.support.DefaultProducer;

/** Sends the exchange body (JSON) plus the task's configured settings to the bridge and replaces the body with the agent output. */
public class AIntegraProducer extends DefaultProducer {
    private final AIntegraEndpoint endpoint;
    public AIntegraProducer(AIntegraEndpoint endpoint) { super(endpoint); this.endpoint = endpoint; }

    @Override
    public void process(Exchange ex) throws Exception {
        String text = ex.getIn().getBody(String.class);
        JsonNode body = text == null || text.isBlank() ? Bridge.JSON.nullNode() : Bridge.JSON.readTree(text);
        ObjectNode req = Bridge.JSON.createObjectNode();
        req.set("body", body);
        req.put("execution_id", ex.getExchangeId());
        ObjectNode props = req.putObject("properties");
        ex.getProperties().forEach((k, v) -> { if (k.startsWith("aintegra.") && v != null) props.put(k.substring(9), String.valueOf(v)); });
        Manifest m = Manifest.get();
        if (m != null) {
            req.set("config", m.config(endpoint.getTask()));
            if (m.workflowId() != null) req.put("workflow_id", m.workflowId());
            req.put("env", m.env());
        }
        Object item = ex.getProperty("aintegraItem");
        if (item != null) {
            ObjectNode scope = req.putObject("scope");
            scope.set("item", LoopAggregation.parse(String.valueOf(item)));
            scope.put("index", ex.getProperty("aintegraIndex", 0, Integer.class));
        }
        String type = endpoint.getAgentType();
        if (type.equals("flow.decision") || type.equals("flow.loop") || type.equals("flow.split")) { control(ex, type, req, m); return; }
        // db.jdbc: engines without a server-side driver (Oracle, SQL Server, …) run here; the server only resolves ${secret.x} and friends
        boolean localJdbc = false;
        if (endpoint.getAgentType().equals("db.jdbc")) {
            ObjectNode probe = req.deepCopy();
            probe.put("resolve_only", true);
            JsonNode cfg = RuntimeBridge.bridge().execute("db.jdbc", probe, 30_000).path("config");
            if (!JdbcAgent.handledByServer(cfg.path("url").asText(""))) { req.set("config", cfg); localJdbc = true; }
        }
        int max = m == null ? 1 : m.maxAttempts(endpoint.getTask());
        JsonNode out = null;
        for (int attempt = 1; ; attempt++) {
            try {
                out = localJdbc ? JdbcAgent.execute(req.path("config"))
                    : RuntimeBridge.bridge().execute(endpoint.getAgentType(), req, m == null ? 120_000 : m.timeoutMs(endpoint.getTask()));
                break;
            } catch (Bridge.BridgeException e) {
                // same rule as the Rust engine: only transient upstream failures are retried, with exponential backoff
                boolean transientError = e.code.equals("UPSTREAM_ERROR") || e.code.equals("TIMEOUT") || e.code.equals("DB_CONNECT");
                if (!transientError || attempt >= max) throw e;
                Thread.sleep(m.backoffMs(endpoint.getTask()) * (1L << (attempt - 1)));
            }
        }
        final JsonNode result = out;
        ex.getMessage().setBody(Bridge.JSON.writeValueAsString(result.path("body")));
        // mapToProperties: "$.body.a.b" (or "$.a.b" on the envelope) becomes an exchange property aintegra.<name>
        if (m != null) m.mapToProperties(endpoint.getTask()).fields().forEachRemaining(e -> {
            if (!e.getValue().isTextual() || !e.getValue().asText().startsWith("$.")) return;
            JsonNode n = result;
            for (String part : e.getValue().asText().substring(2).split("\\.")) n = n.path(part);
            if (!n.isMissingNode()) ex.setProperty("aintegra." + e.getKey(), n.isValueNode() ? n.asText() : n.toString());
        });
        ex.getMessage().setHeader(Exchange.CONTENT_TYPE, "application/json");
        JsonNode status = out.path("attributes").path("http").path("status");
        if (status.isNumber()) ex.getMessage().setHeader(Exchange.HTTP_RESPONSE_CODE, status.asInt());
        out.path("headers").fields().forEachRemaining(h -> { if (h.getValue().isTextual()) ex.getMessage().setHeader(h.getKey(), h.getValue().asText()); });
    }

    /** Exchange property for a control-flow answer; the exported route reads the same names (see aintegra-camel `prop`). */
    static String prop(String kind, String task) {
        return "aintegra" + Character.toUpperCase(kind.charAt(0)) + kind.substring(1) + "_" + (task == null ? "" : task).replaceAll("[^A-Za-z0-9]", "_");
    }

    /** Decisions and loops: the server evaluates conditions and resolves items with the engine's rules; the route branches on the answer. */
    private void control(Exchange ex, String type, ObjectNode req, Manifest m) throws Exception {
        String text = ex.getIn().getBody(String.class);
        String task = endpoint.getTask();
        if (type.equals("flow.decision")) {
            JsonNode out = RuntimeBridge.bridge().execute(type, req, 30_000);
            ex.setProperty(prop("decision", task), String.valueOf(out.path("decision").asBoolean(false)));
            return;
        }
        String op = endpoint.getOp() == null ? "items" : endpoint.getOp();
        if (op.equals("items")) {
            req.put("op", "items");
            JsonNode out = RuntimeBridge.bridge().execute(type, req, 30_000);
            List<String> items = new ArrayList<>();
            for (JsonNode item : out.path("items")) items.add(Bridge.JSON.writeValueAsString(item));
            ex.getMessage().setBody(items);
            return;
        }
        // condition loop: "start" runs before the first pass, "next" after each one
        String indexProp = prop("loopIndex", task);
        int index = op.equals("start") ? 0 : ex.getProperty(indexProp, 0, Integer.class) + 1;
        ex.setProperty(indexProp, index);
        ex.setProperty("aintegraItem", text == null ? "null" : text);
        ex.setProperty("aintegraIndex", index);
        boolean until = m != null && !m.config(task).has("while") && m.config(task).has("until");
        boolean goOn;
        if (op.equals("start") && until) goOn = true; // until: the body always runs once
        else {
            req.put("op", "check");
            req.put("index", index);
            goOn = RuntimeBridge.bridge().execute(type, req, 30_000).path("continue").asBoolean(false);
        }
        ex.setProperty(prop("loop", task), String.valueOf(goOn));
        if (!goOn) { ex.removeProperty("aintegraItem"); ex.removeProperty("aintegraIndex"); } // the loop is over: no current item after it
    }
}
