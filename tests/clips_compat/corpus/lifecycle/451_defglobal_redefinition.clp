; A redefinition replaces the value and the initializer and keeps the position.
(defglobal ?*a* = 1 ?*b* = (+ ?*a* 1) ?*c* = keep)
(defglobal ?*a* = 5)
(defglobal ?*c* = ?*c* ?*c* = (create$ ?*c* c))
(defrule show =>
  (printout t (get-defglobal-list) " " ?*a* " " ?*b* " " ?*c* crlf)
  (build "(defglobal ?*a* = (* 10 ?*b*))")
  (printout t (get-defglobal-list) " " ?*a* " " ?*b* crlf))
