; A file name that `load` cannot use is a notice. It returns FALSE, and the
; rule or callable continues.
(defglobal ?*n* = 7)
(deffunction try (?file) (load ?file))
(defmethod attempt ((?file SYMBOL)) (load ?file))
(defrule r =>
  (load "no/such/file.clp")
  (printout t "after" crlf)
  (printout t (try "no/such/file.clp") "|" (attempt nofile) "|" (load ?*n*) crlf)
  (if (not (load "no/such/file.clp")) then (printout t "handled" crlf)))
