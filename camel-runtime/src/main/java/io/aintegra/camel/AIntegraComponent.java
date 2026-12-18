package io.aintegra.camel;

import java.util.Map;
import org.apache.camel.Endpoint;
import org.apache.camel.support.DefaultComponent;

/** `aintegra:<agent type>?task=<node id>`: runs the step on the AIntegra server's agent bridge. */
public class AIntegraComponent extends DefaultComponent {
    @Override
    protected Endpoint createEndpoint(String uri, String remaining, Map<String, Object> parameters) throws Exception {
        AIntegraEndpoint e = new AIntegraEndpoint(uri, this, remaining);
        e.setTask((String) parameters.remove("task"));
        e.setOp((String) parameters.remove("op"));
        return e;
    }
}
