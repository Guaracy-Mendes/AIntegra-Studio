package io.aintegra.camel;

final class RuntimeBridge {
    private static volatile Bridge instance;
    static Bridge bridge() { if (instance == null) instance = Bridge.fromEnv(); return instance; }
    static void set(Bridge b) { instance = b; }
    private RuntimeBridge() {}
}
