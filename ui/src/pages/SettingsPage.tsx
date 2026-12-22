import { CompliancePanel } from "../components/CompliancePanel";
import SharedSettingsPage from "../shared/pages/SettingsPage";

export default function SettingsPage() {
  return (
    <SharedSettingsPage
      productName="YiXinTrader"
      renderCompliance={() => (
        <CompliancePanel logHint="logs/compliance/<账户>/<YYYYMMDD>.jsonl；运行日志：logs/yixin-trader.log.*" />
      )}
    />
  );
}
