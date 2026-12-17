package io.aintegra.camel;

import com.fasterxml.jackson.databind.JsonNode;
import com.fasterxml.jackson.databind.node.ObjectNode;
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
        }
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
}
