package io.aintegra.camel;

import org.apache.camel.Component;
import org.apache.camel.Consumer;
import org.apache.camel.Processor;
import org.apache.camel.Producer;
import org.apache.camel.support.DefaultEndpoint;

public class AIntegraEndpoint extends DefaultEndpoint {
    private final String agentType;
    private String task;

    public AIntegraEndpoint(String uri, Component component, String agentType) { super(uri, component); this.agentType = agentType; }
    public String getAgentType() { return agentType; }
    public String getTask() { return task; }
    public void setTask(String task) { this.task = task; }
    @Override public Producer createProducer() { return new AIntegraProducer(this); }
    @Override public Consumer createConsumer(Processor processor) { throw new UnsupportedOperationException("aintegra: is producer-only"); }
}
