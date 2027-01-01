using System;
using System.Windows.Forms;

namespace Warehouse
{
    public partial class StockForm
    {
        private Button queryButton;
        private Button saveButton;
        private Button changeButton;

        private void InitializeComponent()
        {
            this.queryButton = new Button();
            this.queryButton.Text = "재고 조회";
            this.queryButton.Click += new EventHandler(this.Query_Click);
            this.saveButton = new Button();
            this.saveButton.Text = "재고 저장";
            this.saveButton.Click += new EventHandler(this.Save_Click);
            this.changeButton = new Button();
            this.changeButton.Text = "재고 수정";
            this.changeButton.Click += new EventHandler(this.Change_Click);
            this.Controls.Add(this.queryButton);
            this.Controls.Add(this.saveButton);
            this.Controls.Add(this.changeButton);
        }
    }
}
