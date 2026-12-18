# frozen_string_literal: true

require "json"

module RailsApiFull
  class HealthController
    def self.index(_env)
      rescued = begin
        raise "asyncify-probe"
      rescue StandardError => e
        e.message
      end
      body = JSON.generate({
        "status" => "ok",
        "runtime_env" => RailsApiFull.runtime_binding_check,
        "ruby" => RUBY_VERSION,
        "platform" => RUBY_PLATFORM,
        "asyncify_rescue" => rescued,
        "railwork_version" => Railwork::VERSION,
      })
      [200, { "content-type" => "application/json; charset=utf-8" }, [body]]
    end

    # Fixture-only: fixed, synthetic reading-list and inventory scenarios.
    def self.d1_client(_env)
      reading = Railwork::D1.connect
      inventory = Railwork::D1.connect("INVENTORY")
      reading.execute("CREATE TABLE IF NOT EXISTS reading (id INTEGER PRIMARY KEY, title TEXT UNIQUE)")
      inventory.execute("CREATE TABLE IF NOT EXISTS stock (id INTEGER PRIMARY KEY, item TEXT, quantity INTEGER CHECK (quantity >= 0), exact_weight TEXT)")
      reading.execute("DELETE FROM reading")
      inventory.execute("DELETE FROM stock")
      reading_insert = reading.prepare("INSERT INTO reading VALUES (?, ?)")
      stock_insert = inventory.prepare("INSERT INTO stock VALUES (?, ?, ?, ?)")
      reading_ok = reading_insert.bind(1, "Lectura de prueba").run
      stock_ok = stock_insert.bind(1, "Sample part", 5, Railwork::D1.exact_text("1.2300")).run
      zero = inventory.execute("UPDATE stock SET quantity = 7 WHERE id = ?", 999)
      guard = begin
        inventory.batch(
          stock_insert.bind(2, "Should roll back", 1, "0.00"),
          inventory.prepare("UPDATE stock SET quantity = -1 WHERE id = ?").bind(1)
        )
        false
      rescue Railwork::D1::OutcomeUnknown
        inventory.query("SELECT COUNT(*) FROM stock WHERE id = ?", 2).rows == [[0]]
      end
      cross_rejected = begin
        reading.batch(reading_insert.bind(3, "No insert"), stock_insert.bind(3, "No insert", 1, "0.00"))
        false
      rescue ArgumentError
        reading.query("SELECT COUNT(*) FROM reading WHERE id = ?", 3).rows == [[0]]
      end
      unknown_binding = begin
        Railwork::D1.connect("UNKNOWN_D1").query("SELECT 1")
        false
      rescue Railwork::D1::BindingError
        true
      end
      precise = begin
        reading.query("SELECT ?", 9_007_199_254_740_993)
        false
      rescue Railwork::D1::PrecisionError => e
        e.before_dispatch? && e.cause_category == :precision
      end
      unsafe_result = begin
        reading.query("SELECT 9007199254740993")
        false
      rescue Railwork::D1::ResultUnavailable => e
        e.result_unavailable? && e.execution_confirmed? && e.cause_category == :precision
      end
      result = {
        "reading" => reading.query("SELECT title FROM reading WHERE id = ?", 1).rows,
        "stock" => inventory.query("SELECT item, exact_weight FROM stock WHERE id = ?", 1).rows,
        "large_exact" => reading.query("SELECT CAST(9007199254740993 AS TEXT)").rows,
        "reading_meta" => reading_ok.statements,
        "stock_meta" => stock_ok.statements,
        "zero_meta" => zero.statements,
        "rollback" => guard, "cross_rejected" => cross_rejected, "unknown_binding" => unknown_binding,
        "precise" => precise, "unsafe_result" => unsafe_result,
      }
      [200, { "content-type" => "application/json" }, [JSON.generate(result)]]
    end

    def self.d1(env)
      response = Railwork::D1.exec_frame(RailsApiFull.read_body(env))
      raise Railwork::D1::Error, "host_d1_exec returned an empty response" if response.nil?

      [200, { "content-type" => "application/octet-stream" }, [response]]
    end
  end
end
