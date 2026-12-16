# frozen_string_literal: true
require "railwork"
require "active_record/connection_adapters/railwork_d1_adapter"
Railwork.register_record_adapter(%w[railwork_d1 d1], "RailworkD1Adapter", "active_record/connection_adapters/railwork_d1_adapter") if Railwork.wasm?
