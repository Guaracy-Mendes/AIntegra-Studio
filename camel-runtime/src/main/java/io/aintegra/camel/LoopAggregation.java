package io.aintegra.camel;

import com.fasterxml.jackson.databind.JsonNode;
import com.fasterxml.jackson.databind.node.ArrayNode;
import com.fasterxml.jackson.databind.node.ObjectNode;
import java.util.List;
import java.util.Map;
import java.util.concurrent.ConcurrentSkipListMap;
import org.apache.camel.AggregationStrategy;
import org.apache.camel.Exchange;

/**
 * Combines the results of a for-each loop or split the way the AIntegra engine does: in item order, as
 * collect (array), merge (objects), concat (arrays), count, first or last. With {@code continueOnError} a
 * failed item becomes {@code {"error": {...}}} instead of failing the loop.
 * Registered as beans {@code aintegraAgg_<mode>} and {@code aintegraAgg_<mode>_cont}.
 */
public class LoopAggregation implements AggregationStrategy {
    public static final List<String> MODES = List.of("collect", "merge", "concat", "count", "first", "last");
    private static final String RESULTS = "aintegraLoopResults";
    private final String mode;
    private final boolean continueOnError;

    public LoopAggregation(String mode, boolean continueOnError) { this.mode = mode; this.continueOnError = continueOnError; }

    /** Binds every mode, with and without continue-on-error, under the names the exported routes use. */
    public static void bindAll(java.util.function.BiConsumer<String, Object> bind) {
        for (String m : MODES) { bind.accept("aintegraAgg_" + m, new LoopAggregation(m, false)); bind.accept("aintegraAgg_" + m + "_cont", new LoopAggregation(m, true)); }
    }

    @Override
    public Exchange aggregate(Exchange oldEx, Exchange newEx) {
        Exception e = newEx.getException();
        if (e != null && !continueOnError) return newEx; // the split stops and the error propagates
        int index = newEx.getProperty(Exchange.SPLIT_INDEX, 0, Integer.class);
        JsonNode value;
        if (e != null) {
            ObjectNode err = Bridge.JSON.createObjectNode();
            ObjectNode inner = err.putObject("error");
            inner.put("code", e instanceof Bridge.BridgeException b ? b.code : "ERROR");
            inner.put("message", e.getMessage());
            value = err;
            newEx.setException(null);
        } else {
            value = parse(newEx.getMessage().getBody(String.class));
        }
        Exchange acc = oldEx == null ? newEx : oldEx;
        @SuppressWarnings("unchecked")
        Map<Integer, JsonNode> results = acc.getProperty(RESULTS, Map.class);
        if (results == null) { results = new ConcurrentSkipListMap<>(); acc.setProperty(RESULTS, results); }
        results.put(index, value);
        return acc;
    }

    @Override
    public void onCompletion(Exchange exchange, Exchange input) {
        @SuppressWarnings("unchecked")
        Map<Integer, JsonNode> results = exchange == null ? null : exchange.getProperty(RESULTS, Map.class);
        if (exchange != null && exchange.getException() != null) return;
        String body;
        try { body = Bridge.JSON.writeValueAsString(combine(results == null ? List.of() : List.copyOf(results.values()))); }
        catch (Exception ex) { throw new IllegalStateException(ex); }
        for (Exchange x : new Exchange[] { exchange, input }) {
            if (x == null) continue;
            x.removeProperty(RESULTS);
            x.removeProperty("aintegraItem");
            x.removeProperty("aintegraIndex");
            x.getMessage().setBody(body);
            x.getMessage().setHeader(Exchange.CONTENT_TYPE, "application/json");
        }
    }

    JsonNode combine(List<JsonNode> results) {
        switch (mode) {
            case "merge": {
                ObjectNode o = Bridge.JSON.createObjectNode();
                results.forEach(r -> { if (r.isObject()) o.setAll((ObjectNode) r); });
                return o;
            }
            case "concat": {
                ArrayNode a = Bridge.JSON.createArrayNode();
                results.forEach(r -> { if (r.isArray()) a.addAll((ArrayNode) r); else a.add(r); });
                return a;
            }
            case "count": return Bridge.JSON.createObjectNode().put("count", results.size());
            case "first": return results.isEmpty() ? Bridge.JSON.nullNode() : results.get(0);
            case "last": return results.isEmpty() ? Bridge.JSON.nullNode() : results.get(results.size() - 1);
            default: {
                ArrayNode a = Bridge.JSON.createArrayNode();
                a.addAll(results);
                return a;
            }
        }
    }

    static JsonNode parse(String text) {
        if (text == null || text.isBlank()) return Bridge.JSON.nullNode();
        try { return Bridge.JSON.readTree(text); } catch (Exception e) { return Bridge.JSON.getNodeFactory().textNode(text); }
    }
}
