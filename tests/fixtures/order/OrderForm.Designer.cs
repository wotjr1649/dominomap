using System;
using System.Windows.Forms;

namespace Shop
{
    public partial class OrderForm
    {
        private Button saveButton;

        private void InitializeComponent()
        {
            this.saveButton = new Button();
            this.saveButton.Text = "주문 저장";
            this.saveButton.Click += new EventHandler(this.Save_Click);
            this.Controls.Add(this.saveButton);
        }
    }
}
