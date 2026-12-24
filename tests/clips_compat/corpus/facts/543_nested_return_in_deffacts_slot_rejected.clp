(deftemplate t (multislot m))
(deffacts d (a 1) (t (m 1 (if TRUE then (return) else 2))))
