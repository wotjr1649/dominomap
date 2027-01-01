using System;
using System.Data;
using System.Windows.Forms;

namespace Dispatch
{
    public class ShipmentList : Form
    {
        private readonly Button edit = new Button();
        private readonly Label status = new Label();
        private readonly DataRow row;

        public ShipmentList(DataRow row)
        {
            this.row = row;
            this.edit.Text = "배송 편집";
            this.edit.Click += Edit_Click;
            this.Controls.Add(edit);
            this.Controls.Add(status);
        }

        private void Edit_Click(object sender, EventArgs e)
        {
            var dialog = new ShipmentEditor((int)row["ShipmentId"], row["Memo"]);
            var result = dialog.ShowDialog(this);
            if (result == DialogResult.OK)
            {
                RefreshStatus(dialog.SavedId);
            }
        }

        private void RefreshStatus(int savedId)
        {
            this.status.Text = savedId.ToString();
        }
    }
}
