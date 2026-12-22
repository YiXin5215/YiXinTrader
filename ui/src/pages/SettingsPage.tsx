import { CompliancePanel } from "../components/CompliancePanel";
import SharedSettingsPage from "../shared/pages/SettingsPage";

export default function SettingsPage() {
  return (
    <SharedSettingsPage
      productName="YiXinTrader"
      renderCompliance={() => <CompliancePanel />}
    />
  );
}
