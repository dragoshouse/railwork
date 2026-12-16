# MongoDB adapter (experimental)

Declare and lock `railwork-mongo` and load `railwork_mongo`. The adapter uses stateless OP_MSG with native BSON encoding and a Mongoid compatibility layer. Keep credentials in bindings. Workerd verification uses a local simulated MongoDB server; this is not a full Mongoid or managed-cluster certification.
