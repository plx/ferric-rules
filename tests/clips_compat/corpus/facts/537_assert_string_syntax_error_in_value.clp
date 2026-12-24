; The empty assert is the first error. CLIPS has not read the second value yet.
(deftemplate t (slot a))
(defrule r
  =>
  (printout t before crlf)
  (printout t (assert-string "(t (a (assert) 1))") crlf)
  (printout t after crlf))
