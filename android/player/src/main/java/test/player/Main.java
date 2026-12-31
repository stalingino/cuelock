package test.player;
import android.app.Activity; import android.content.Intent; import android.media.*; import android.os.Bundle; import android.widget.TextView;
public class Main extends Activity {
  static MediaPlayer p;
  public void onCreate(Bundle b){ super.onCreate(b); go(getIntent()); }
  public void onNewIntent(Intent i){ go(i); }
  void go(Intent i){
    boolean block=i.getBooleanExtra("block",false);
    getSystemService(AudioManager.class).setAllowedCapturePolicy(block?AudioAttributes.ALLOW_CAPTURE_BY_SYSTEM:AudioAttributes.ALLOW_CAPTURE_BY_ALL);
    if(p!=null)p.release();
    p=MediaPlayer.create(this,R.raw.speech,new AudioAttributes.Builder().setUsage(AudioAttributes.USAGE_MEDIA).setContentType(AudioAttributes.CONTENT_TYPE_MOVIE).build(),0);
    p.setLooping(true); p.start();
    TextView t=new TextView(this); t.setTextSize(30); t.setPadding(40,200,40,40); t.setText(block?"Playing, capture blocked":"Playing, capture allowed"); setContentView(t);
  }
}
