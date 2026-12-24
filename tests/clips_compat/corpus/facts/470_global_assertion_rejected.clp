; The initializer is checked before any of it runs, so it prints nothing.
(deftemplate item (slot n (type INTEGER)))
(defglobal ?*g* = (progn (printout t "unexpected" crlf) (assert (item (n abc)))))
