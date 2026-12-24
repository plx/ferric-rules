; A reset keeps the deffacts it found; the next command may replace them.
(deffacts seed (item old))
(defglobal ?*resetting* = FALSE)
(defglobal
  ?*seed* = (if ?*resetting* then (build "(deffacts seed (item new))") else none)
  ?*more* = (if ?*resetting* then (build "(deffacts more (item more))") else none))
(defglobal ?*resetting* = TRUE)
(deffacts last (last (build "(deffacts last (item last))")))
