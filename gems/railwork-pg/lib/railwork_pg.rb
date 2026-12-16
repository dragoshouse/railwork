# frozen_string_literal: true
require "railwork"
require "active_record/connection_adapters/railwork_postgresql_adapter"
Railwork.register_record_adapter(["railwork_postgresql"], "RailworkPostgresqlAdapter", "active_record/connection_adapters/railwork_postgresql_adapter")
Railwork.register_record_adapter(["postgresql"], "RailworkPostgresqlAdapter", "active_record/connection_adapters/railwork_postgresql_adapter") if Railwork.wasm?
